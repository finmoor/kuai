package io.github.finmoor.kuai.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.UriHandler
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.CellChange
import io.github.finmoor.kuai.core.ChangeTone
import io.github.finmoor.kuai.core.PreviewDiffView
import io.github.finmoor.kuai.core.PreviewView
import io.github.finmoor.kuai.core.RowChange
import io.github.finmoor.kuai.core.SheetChanges

/** 两版预览的对比：表格逐行列出改动；转成文字的照普通改动画；只有一版能看的照看文件的画。`sided`：底下有两面切换；
 * `top` 是最上面的一行。 */
@Composable
internal fun PreviewDiffBody(view: PreviewDiffView, sided: Boolean, pad: PaddingValues, top: @Composable () -> Unit, onRetry: () -> Unit) {
    if (view.said.isNotEmpty() && view.only == null) {
        Below(pad) { Empty(R.drawable.ic_triangle_alert, view.said, bad = true, action = stringResource(R.string.retry), onAction = onRetry) }
        return
    }
    val lines = view.lines
    val only = view.only
    val head = @Composable { note: String ->
        Column {
            top()
            if (view.said.isNotEmpty()) Said(view.said, view.bad, onRetry)
            if (note.isNotEmpty()) SumLine { Sum(note) }
        }
    }
    when {
        view.empty.isNotEmpty() -> Below(pad) {
            head("")
            Blank(R.drawable.ic_file, view.empty)
        }
        view.sheets.isNotEmpty() -> SheetsDiff(view.sheets, view.note, pad) { head("") }
        lines != null -> DiffLines(lines, pad) {
            head(listOf(if (sided) "" else stringResource(R.string.converted_text), view.note).filter { it.isNotEmpty() }.joinToString(" · "))
        }
        only != null -> PreviewOne(only, pad) { head("") }
    }
}

/** 是新增的还是删除的；有一版转不了的写原因，能重试。 */
@Composable
private fun Said(text: String, bad: Boolean, onRetry: () -> Unit) = SumLine {
    Sum(text, if (bad) kuai.bad else kuai.mute)
    if (bad) TextLink(stringResource(R.string.retry), onClick = onRetry)
}

/** 只有一版能看的：照看文件的画。链接只开网址，指向仓库里的在这里打不开。 */
@Composable
private fun PreviewOne(view: PreviewView, pad: PaddingValues, top: @Composable () -> Unit) {
    val context = LocalContext.current
    when (view) {
        is PreviewView.Sheets -> SheetsView(view.sheets, view.cut, pad, top)
        is PreviewView.Text -> PlainLines(view.text, pad) {
            Column {
                top()
                CutBand(view.cut)
            }
        }
        is PreviewView.Html -> Below(pad) {
            top()
            HtmlView(view.text)
        }
        is PreviewView.Markdown -> {
            val handler = remember {
                object : UriHandler {
                    override fun openUri(uri: String) {
                        if (uri.contains("://") || uri.startsWith("mailto:")) openUrl(context, uri)
                    }
                }
            }
            CompositionLocalProvider(LocalUriHandler provides handler) {
                BoxWithConstraints(Modifier.fillMaxSize()) {
                    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(pad.wideIn(maxWidth))) {
                        top()
                        CutBand(view.cut)
                        Column(Modifier.padding(horizontal = EDGE)) { Markdown(view.blocks) }
                    }
                }
            }
        }
        is PreviewView.None, is PreviewView.Refused -> {}
    }
}

/** 几张工作表：先看头一张有改动的。 */
@Composable
private fun SheetsDiff(sheets: List<SheetChanges>, note: String, pad: PaddingValues, top: @Composable () -> Unit) {
    val first = remember(sheets) { sheets.indexOfFirst { it.mark.isNotEmpty() || it.summary.isNotEmpty() }.coerceAtLeast(0) }
    var at by remember(sheets) { mutableIntStateOf(first) }
    val sheet = sheets[at.coerceIn(sheets.indices)]
    val about = listOf(sheet.summary, sheet.note, note).filter { it.isNotEmpty() }.joinToString(" · ")
    val head = @Composable {
        Column {
            top()
            if (sheets.size > 1) SheetChips(sheets.map { it.name to it.mark }, at) { at = it }
            if (about.isNotEmpty()) SumLine { Sum(about) }
        }
    }
    val whole = sheet.whole
    var picked by remember(sheet) { mutableStateOf<CellChange?>(null) }
    if (whole != null) {
        Column(Modifier.fillMaxSize().padding(top = pad.calculateTopPadding())) {
            head()
            key(at) { SheetTable(whole, pad.calculateBottomPadding()) }
        }
        return
    }
    BoxWithConstraints(Modifier.fillMaxSize()) {
        LazyColumn(Modifier.fillMaxSize(), contentPadding = pad.wideIn(maxWidth)) {
            item { head() }
            if (sheet.rows.isEmpty()) item { Blank(R.drawable.ic_file, stringResource(R.string.no_change_in_sheet)) }
            items(sheet.rows) { RowDiff(it) { cell -> picked = cell } }
        }
    }
    picked?.let { CellSheet(it) { picked = null } }
}

/** 改了的一行：头两格认出是哪一行，下面每个改了的格子一行。 */
@Composable
private fun RowDiff(row: RowChange, onCell: (CellChange) -> Unit) {
    val p = kuai
    Column(Modifier.fillMaxWidth().padding(bottom = 16.dp)) {
        Row(
            Modifier.fillMaxWidth().padding(start = EDGE, end = EDGE, top = 4.dp, bottom = 2.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Text(
                row.title,
                color = p.fg,
                fontSize = 16.sp,
                lineHeight = 23.sp,
                fontWeight = FontWeight.Medium,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            val tone = when (row.tone) {
                ChangeTone.ADDED -> p.ga
                ChangeTone.REMOVED -> p.gd
                ChangeTone.CHANGED -> p.mute
            }
            Text(row.mark, color = tone, fontSize = 14.sp)
        }
        if (row.text.isNotEmpty()) Text(row.text, color = p.mute, fontSize = 13.5.sp, lineHeight = 20.sp, modifier = Modifier.padding(horizontal = EDGE))
        row.cells.forEach { CellLine(it) { onCell(it) } }
    }
}

/** 一格：列名，旧值划掉，新值跟着；空的写「空」。点开看全文、复制。 */
@Composable
private fun CellLine(cell: CellChange, onClick: () -> Unit) {
    val p = kuai
    val empty = stringResource(R.string.empty_cell)
    Row(
        Modifier.fillMaxWidth().rowTap(onClick = onClick).padding(horizontal = EDGE, vertical = 5.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Text(
            cell.column,
            color = p.mute,
            fontSize = 13.5.sp,
            lineHeight = 20.sp,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(0.3f),
        )
        Text(
            buildAnnotatedString {
                if (cell.old.isEmpty()) {
                    withStyle(SpanStyle(color = p.dim)) { append(empty) }
                } else {
                    withStyle(SpanStyle(color = p.gd, background = p.del, textDecoration = TextDecoration.LineThrough)) { append(oneLine(cell.old)) }
                }
                withStyle(SpanStyle(color = p.dim)) { append("  →  ") }
                if (cell.new.isEmpty()) {
                    withStyle(SpanStyle(color = p.dim)) { append(empty) }
                } else {
                    withStyle(SpanStyle(color = p.ga, background = p.add)) { append(oneLine(cell.new)) }
                }
            },
            fontSize = 14.sp,
            lineHeight = 21.sp,
            maxLines = 6,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(0.7f),
        )
    }
}

/** 点开的一格：旧值、新值的全文，各能复制。 */
@Composable
private fun CellSheet(cell: CellChange, onDismiss: () -> Unit) {
    val p = kuai
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    Sheet(onDismiss, cell.column) {
        Column(Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState()).padding(horizontal = EDGE)) {
            listOf(cell.old to (p.gd to p.del), cell.new to (p.ga to p.add)).forEach { (text, tint) ->
                Text(
                    text.ifEmpty { stringResource(R.string.empty_cell) },
                    color = if (text.isEmpty()) p.dim else tint.first,
                    fontSize = 14.5.sp,
                    lineHeight = 21.sp,
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(bottom = 8.dp)
                        .clip(RoundedCornerShape(16.dp))
                        .background(if (text.isEmpty()) p.hov else tint.second)
                        .padding(horizontal = 16.dp, vertical = 10.dp),
                )
            }
        }
        listOf(R.string.copy_new to cell.new, R.string.copy_old to cell.old).forEach { (label, text) ->
            if (text.isNotEmpty()) {
                MenuRow(R.drawable.ic_copy, stringResource(label)) {
                    copyText(clipboard, scope, text)
                    onDismiss()
                }
            }
        }
    }
}
