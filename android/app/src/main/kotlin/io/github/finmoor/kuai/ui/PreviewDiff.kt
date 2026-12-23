package io.github.finmoor.kuai.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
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
import androidx.compose.ui.text.style.TextAlign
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

/** 两版预览的对比：表格逐行列出改动；转成文字的照普通改动画；只有一版能看的照看文件的画。`sided`：上面有两面切换。 */
@Composable
internal fun ColumnScope.PreviewDiffBody(view: PreviewDiffView, sided: Boolean, onRetry: () -> Unit) {
    if (view.said.isNotEmpty() && view.only == null) {
        Empty(R.drawable.ic_triangle_alert, view.said, bad = true, action = stringResource(R.string.retry), onAction = onRetry)
        return
    }
    if (view.said.isNotEmpty()) Said(view.said, view.bad, onRetry)
    val lines = view.lines
    val only = view.only
    when {
        view.empty.isNotEmpty() -> Text(
            view.empty,
            color = kuai.mute,
            fontSize = 14.5.sp,
            textAlign = TextAlign.Center,
            modifier = Modifier.fillMaxWidth().padding(vertical = 64.dp),
        )
        view.sheets.isNotEmpty() -> SheetsDiff(view.sheets, view.note)
        lines != null -> {
            val head = listOf(if (sided) "" else stringResource(R.string.converted_text), view.note).filter { it.isNotEmpty() }
            if (head.isNotEmpty()) Summary(head.joinToString(" · "))
            DiffLines(lines)
        }
        only != null -> PreviewOne(only)
    }
}

/** 顶上一句：是新增的还是删除的；有一版转不了的写原因，能重试。 */
@Composable
private fun Said(text: String, bad: Boolean, onRetry: () -> Unit) {
    val p = kuai
    Row(
        Modifier.wide().padding(start = 20.dp, end = if (bad) 8.dp else 20.dp, bottom = if (bad) 0.dp else 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(text, color = if (bad) p.red else p.mute, fontSize = 13.5.sp, lineHeight = 19.sp, modifier = Modifier.weight(1f))
        if (bad) TextLink(stringResource(R.string.retry), onRetry)
    }
}

@Composable
private fun Summary(text: String) {
    Text(
        text,
        color = kuai.mute,
        fontSize = 13.sp,
        lineHeight = 19.sp,
        fontWeight = FontWeight.Medium,
        modifier = Modifier.wide().padding(horizontal = 20.dp, vertical = 6.dp),
    )
}

/** 只有一版能看的：照看文件的画。链接只开网址，指向仓库里的在这里打不开。 */
@Composable
private fun PreviewOne(view: PreviewView) {
    val context = LocalContext.current
    when (view) {
        is PreviewView.Sheets -> SheetsView(view.sheets, view.cut)
        is PreviewView.Text -> {
            CutBand(view.cut)
            PlainLines(view.text)
        }
        is PreviewView.Html -> HtmlView(view.text)
        is PreviewView.Markdown -> {
            val handler = remember {
                object : UriHandler {
                    override fun openUri(uri: String) {
                        if (uri.contains("://") || uri.startsWith("mailto:")) openUrl(context, uri)
                    }
                }
            }
            CutBand(view.cut)
            CompositionLocalProvider(LocalUriHandler provides handler) {
                BoxWithConstraints(Modifier.fillMaxSize()) {
                    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(horizontal = 16.dp + sideOf(maxWidth), vertical = 12.dp)) {
                        Markdown(view.blocks)
                        Spacer(Modifier.height(24.dp).navigationBarsPadding())
                    }
                }
            }
        }
        is PreviewView.None, is PreviewView.Refused -> {}
    }
}

/** 几张工作表：先看头一张有改动的。 */
@Composable
private fun SheetsDiff(sheets: List<SheetChanges>, note: String) {
    val p = kuai
    val first = remember(sheets) { sheets.indexOfFirst { it.mark.isNotEmpty() || it.summary.isNotEmpty() }.coerceAtLeast(0) }
    var at by remember(sheets) { mutableIntStateOf(first) }
    if (sheets.size > 1) SheetChips(sheets.map { it.name to it.mark }, at) { at = it }
    val sheet = sheets[at.coerceIn(sheets.indices)]
    val about = listOf(sheet.summary, sheet.note, note).filter { it.isNotEmpty() }.joinToString(" · ")
    if (about.isNotEmpty()) Summary(about)
    val whole = sheet.whole
    var picked by remember(sheet) { mutableStateOf<CellChange?>(null) }
    when {
        whole != null -> key(at) { SheetTable(whole) }
        sheet.rows.isEmpty() -> Text(
            stringResource(R.string.no_change_in_sheet),
            color = p.mute,
            fontSize = 14.5.sp,
            textAlign = TextAlign.Center,
            modifier = Modifier.fillMaxWidth().padding(vertical = 64.dp),
        )
        else -> key(at) {
            BoxWithConstraints(Modifier.fillMaxSize()) {
                LazyColumn(
                    Modifier.fillMaxSize(),
                    contentPadding = PaddingValues(horizontal = 16.dp + sideOf(maxWidth), vertical = 6.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    items(sheet.rows) { RowCard(it) { cell -> picked = cell } }
                    item { Spacer(Modifier.height(8.dp).navigationBarsPadding()) }
                }
            }
        }
    }
    picked?.let { CellSheet(it) { picked = null } }
}

/** 改了的一行：头两格认出是哪一行，下面每个改了的格子一行。 */
@Composable
private fun RowCard(row: RowChange, onCell: (CellChange) -> Unit) {
    val p = kuai
    Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(14.dp)).background(p.surf).padding(vertical = 10.dp)) {
        Row(
            Modifier.fillMaxWidth().padding(horizontal = 14.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Text(
                row.title,
                color = p.fg,
                fontSize = 15.sp,
                fontWeight = FontWeight.SemiBold,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            val tone = when (row.tone) {
                ChangeTone.ADDED -> p.green
                ChangeTone.REMOVED -> p.red
                ChangeTone.CHANGED -> p.mute
            }
            Text(row.mark, color = tone, fontSize = 13.sp)
        }
        if (row.text.isNotEmpty()) {
            Text(row.text, color = p.mute, fontSize = 13.5.sp, lineHeight = 20.sp, modifier = Modifier.padding(start = 14.dp, end = 14.dp, top = 4.dp))
        }
        row.cells.forEach { CellLine(it) { onCell(it) } }
    }
}

/** 一格：列名，旧值划掉，新值跟着；空的写「空」。点开看全文、复制。 */
@Composable
private fun CellLine(cell: CellChange, onClick: () -> Unit) {
    val p = kuai
    val empty = stringResource(R.string.empty_cell)
    Row(
        Modifier.fillMaxWidth().clickable(onClick = onClick).padding(horizontal = 14.dp, vertical = 5.dp),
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
                    withStyle(SpanStyle(color = p.delFg, background = p.delBg, textDecoration = TextDecoration.LineThrough)) { append(oneLine(cell.old)) }
                }
                withStyle(SpanStyle(color = p.dim)) { append("  →  ") }
                if (cell.new.isEmpty()) {
                    withStyle(SpanStyle(color = p.dim)) { append(empty) }
                } else {
                    withStyle(SpanStyle(color = p.addFg, background = p.addBg)) { append(oneLine(cell.new)) }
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
    Sheet(onDismiss) {
        MenuTitle(cell.column)
        Column(Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState()).padding(horizontal = 18.dp)) {
            listOf(cell.old to (p.delFg to p.delBg), cell.new to (p.addFg to p.addBg)).forEach { (text, tint) ->
                Text(
                    text.ifEmpty { stringResource(R.string.empty_cell) },
                    color = if (text.isEmpty()) p.dim else tint.first,
                    fontSize = 14.5.sp,
                    lineHeight = 21.sp,
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(bottom = 8.dp)
                        .clip(RoundedCornerShape(10.dp))
                        .background(if (text.isEmpty()) p.surf else tint.second)
                        .padding(horizontal = 12.dp, vertical = 9.dp),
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
