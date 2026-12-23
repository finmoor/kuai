package io.github.finmoor.kuai.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.rememberScrollableState
import androidx.compose.foundation.gestures.scrollable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.wrapContentWidth
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.SheetView
import io.github.finmoor.kuai.core.cellIsNumber
import kotlin.math.roundToInt

/** 列宽的上下限（dp）：再长的截断，点一下在底部看全文 */
private const val COL_MIN = 48f
private const val COL_MAX = 240f

/** 格子里最多画这么多个字：再多也看不见 */
private const val CELL_MAX = 200

/** 插件转出来的表格：几张工作表时顶上一排，点了切换；没给全的在下面写明。 */
@Composable
internal fun SheetsView(sheets: List<SheetView>, cut: String) {
    var at by rememberSaveable { mutableIntStateOf(0) }
    val now = at.coerceIn(0, (sheets.size - 1).coerceAtLeast(0))
    Column(Modifier.fillMaxSize()) {
        if (sheets.size > 1) SheetChips(sheets.map { it.name to "" }, now) { at = it }
        val sheet = sheets.getOrNull(now)
        CutBand(listOf(sheet?.cut.orEmpty(), cut).filter { it.isNotEmpty() }.joinToString(" · "))
        if (sheet == null || (sheet.rows.isEmpty() && sheet.tail.isEmpty())) {
            Text(stringResource(R.string.sheet_empty), color = kuai.mute, fontSize = 14.5.sp, modifier = Modifier.padding(horizontal = 16.dp, vertical = 14.dp))
        } else {
            // 换一张从头看起
            key(now) { SheetTable(sheet) }
        }
    }
}

/** 几张工作表里选一张：名称，后面可以跟几个字（改了几处）。 */
@Composable
internal fun SheetChips(sheets: List<Pair<String, String>>, at: Int, onPick: (Int) -> Unit) {
    val p = kuai
    val shape = RoundedCornerShape(15.dp)
    Row(
        Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 12.dp, vertical = 8.dp),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        sheets.forEachIndexed { i, (name, mark) ->
            val on = i == at
            Row(
                Modifier
                    .clip(shape)
                    .background(if (on) p.sel else Color.Transparent)
                    .border(1.dp, if (on) p.sel else p.line, shape)
                    .selectable(selected = on, role = Role.Tab) { onPick(i) }
                    .padding(horizontal = 14.dp, vertical = 6.dp),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(name, color = if (on) p.fg else p.mute, fontSize = 13.5.sp, maxLines = 1)
                if (mark.isNotEmpty()) Text(mark, color = if (on) p.accText else p.dim, fontSize = 13.5.sp, maxLines = 1)
            }
        }
    }
}

internal fun oneLine(text: String) = text.take(CELL_MAX).replace("\r\n", " ").replace('\n', ' ').replace('\r', ' ').replace('\t', ' ')

/**
 * 一张表：行号、列名固定，上下滚的是列表，左右滚各行一起动；只画看得见的列。头一行是列名的（`head`）留在列号下面。
 * 点一格选中，底部写出它的全文，可以复制，再点一次收起。
 */
@Composable
internal fun SheetTable(sheet: SheetView) {
    val p = kuai
    val density = LocalDensity.current
    val measurer = rememberTextMeasurer()
    val style = TextStyle(fontSize = 13.sp)
    val bold = style.copy(fontWeight = FontWeight.SemiBold)
    val mono = TextStyle(fontSize = 11.5.sp, fontFamily = FontFamily.Monospace)
    // 高度跟系统字号走
    val rowHeight = with(density) { 32.sp.toDp() }
    val pad = 10.dp
    // 各列的宽（像素）：头一行是粗的，都照粗的量
    val widths = remember(sheet, density) {
        val extra = with(density) { (pad * 2 + 2.dp).toPx() }
        val (low, high) = with(density) { COL_MIN.dp.toPx() to COL_MAX.dp.toPx() }
        IntArray(sheet.columns.size) { i ->
            val column = sheet.columns[i]
            val text = maxOf(measurer.measure(column.widest, bold).size.width, measurer.measure(column.name, style).size.width)
            (text + extra).coerceIn(low, high).roundToInt()
        }
    }
    val starts = remember(widths) { IntArray(widths.size + 1).also { for (i in widths.indices) it[i + 1] = it[i] + widths[i] } }
    val gutter = remember(sheet, density) { with(density) { measurer.measure(sheet.rows.size.toString(), mono).size.width.toDp() } + pad * 2 }
    var picked by remember { mutableStateOf<Pair<Int, Int>?>(null) }
    var left by remember { mutableFloatStateOf(0f) }
    val list = rememberLazyListState()
    Column(Modifier.fillMaxSize()) {
        BoxWithConstraints(Modifier.weight(1f).fillMaxWidth()) {
            val room = with(density) { (maxWidth - gutter).toPx() }.coerceAtLeast(1f)
            val most = (starts.last() - room).coerceAtLeast(0f)
            if (left > most) left = most
            val drag = rememberScrollableState { delta ->
                val to = (left - delta).coerceIn(0f, most)
                val used = left - to
                left = to
                used
            }
            val shown by remember(starts, room) {
                derivedStateOf {
                    var first = 0
                    while (first < widths.size && starts[first + 1] <= left) first++
                    var last = first
                    while (last < widths.size && starts[last] < left + room) last++
                    first until last
                }
            }
            // 格子右边、下边的线
            val lines = Modifier.drawBehind {
                val w = 1.dp.toPx()
                drawLine(p.line, Offset(size.width - w / 2, 0f), Offset(size.width - w / 2, size.height), w)
                drawLine(p.line, Offset(0f, size.height - w / 2), Offset(size.width, size.height - w / 2), w)
            }
            val cells: @Composable (@Composable (Int, Modifier) -> Unit) -> Unit = { cell ->
                Box(Modifier.fillMaxWidth().height(rowHeight).clipToBounds()) {
                    Row(
                        Modifier
                            .wrapContentWidth(Alignment.Start, unbounded = true)
                            .offset { IntOffset(starts[shown.first] - left.roundToInt(), 0) },
                    ) {
                        for (col in shown) {
                            key(col) { cell(col, Modifier.width(with(density) { widths[col].toDp() }).height(rowHeight)) }
                        }
                    }
                }
            }
            Column(Modifier.fillMaxSize().scrollable(drag, Orientation.Horizontal)) {
                Row(Modifier.fillMaxWidth().background(p.surf)) {
                    Box(Modifier.width(gutter).height(rowHeight).then(lines))
                    cells { col, size ->
                        Box(size.then(lines), contentAlignment = Alignment.Center) { Text(sheet.columns[col].name, color = p.mute, style = style, maxLines = 1) }
                    }
                }
                val rowOf: @Composable (Int) -> Unit = { row ->
                    val line = sheet.rows[row]
                    val named = sheet.head && row == 0
                    Row(Modifier.fillMaxWidth().then(if (named) Modifier.background(p.surf) else Modifier)) {
                        Box(Modifier.width(gutter).height(rowHeight).background(p.surf).then(lines).padding(horizontal = pad), contentAlignment = Alignment.CenterEnd) {
                            Text((row + 1).toString(), color = p.mute, style = mono, maxLines = 1)
                        }
                        cells { col, size ->
                            val value = line.getOrElse(col) { "" }
                            val number = remember(value) { cellIsNumber(value) }
                            val on = picked == row to col
                            Box(
                                size
                                    .then(lines)
                                    .then(if (on) Modifier.background(p.sel).border(2.dp, p.acc) else Modifier)
                                    .clickable(remember { MutableInteractionSource() }, indication = null) { picked = if (on) null else row to col }
                                    .padding(horizontal = pad),
                                contentAlignment = if (number) Alignment.CenterEnd else Alignment.CenterStart,
                            ) {
                                if (value.isNotEmpty()) {
                                    Text(
                                        oneLine(value),
                                        color = p.fg,
                                        style = if (named) bold else style,
                                        textAlign = if (number) TextAlign.End else TextAlign.Start,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                }
                            }
                        }
                    }
                }
                val above = if (sheet.head && sheet.rows.isNotEmpty()) 1 else 0
                if (above > 0) rowOf(0)
                LazyColumn(Modifier.fillMaxSize(), state = list) {
                    items(sheet.rows.size - above) { rowOf(it + above) }
                    if (sheet.tail.isNotEmpty()) {
                        item { Text(sheet.tail, color = p.mute, fontSize = 13.sp, modifier = Modifier.padding(horizontal = 16.dp, vertical = 10.dp)) }
                    }
                    item { Box(Modifier.navigationBarsPadding()) }
                }
            }
        }
        val cell = picked
        val value = cell?.let { sheet.rows.getOrNull(it.first)?.getOrNull(it.second) }.orEmpty()
        if (cell != null && value.isNotEmpty()) {
            CellPanel(sheet.columns[cell.second].name + (cell.first + 1), value)
        }
    }
}

/** 选中的格子：位置、全文（长的能滚，可选中文字）、复制。 */
@Composable
private fun CellPanel(place: String, value: String) {
    val p = kuai
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    Column(Modifier.fillMaxWidth().background(p.raised)) {
        Box(Modifier.fillMaxWidth().height(1.dp).background(p.line))
        Row(
            Modifier.fillMaxWidth().padding(start = 16.dp, end = 6.dp, top = 4.dp, bottom = 4.dp).navigationBarsPadding(),
            verticalAlignment = Alignment.Top,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(place, color = p.mute, fontSize = 13.sp, fontFamily = FontFamily.Monospace, modifier = Modifier.padding(top = 11.dp))
            Box(Modifier.weight(1f).heightIn(max = 160.dp).verticalScroll(rememberScrollState()).padding(vertical = 10.dp)) {
                SelectionContainer { Text(value, color = p.fg, fontSize = 14.5.sp, lineHeight = 21.sp) }
            }
            BarButton(R.drawable.ic_copy, stringResource(R.string.copy)) { copyText(clipboard, scope, value) }
        }
    }
}
