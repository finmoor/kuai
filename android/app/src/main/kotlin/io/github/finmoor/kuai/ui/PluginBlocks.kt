package io.github.finmoor.kuai.ui

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.LinkTarget
import io.github.finmoor.kuai.core.ViewHandle
import io.github.finmoor.kuai.core.WorkDone
import io.github.finmoor.kuai.core.fileAt
import io.github.finmoor.kuai.front.FileView
import io.github.finmoor.kuai.front.ViewBlock
import io.github.finmoor.kuai.front.ViewButton
import io.github.finmoor.kuai.front.ViewColumn
import io.github.finmoor.kuai.front.ViewGoes
import io.github.finmoor.kuai.front.ViewItem
import io.github.finmoor.kuai.front.ViewRow
import io.github.finmoor.kuai.front.ViewShape
import kotlinx.coroutines.launch

// 插件给的内容画成 Kuai 的样子：页面、会话的面板共用。画什么由公用层算好（fr-front 的 view.rs），这里只管样子：
// 表格每行一条，行里的按钮收进弹层。长的表格、改动一行一项，滑到了才画。

/** 表格里点开的一行。 */
private class RowOpen(val columns: List<ViewColumn>, val row: ViewRow)

/** 一份内容上点着的、填着的：换到左栏另一项时从头来。`onLeave`：往输入框里插了字（盖在上面的弹层收起）。 */
@Stable
internal class ViewUi(private val handle: ViewHandle, val desk: PluginDesk, private val onLeave: () -> Unit = {}) {
    /** 正在执行的：按钮的编号，表格里的加上行的编号 */
    private val busy = mutableStateListOf<String>()
    private var confirm by mutableStateOf<Pair<ViewButton, String>?>(null)
    private var row by mutableStateOf<RowOpen?>(null)

    // 表单：他改过的几格（内容更新了也不冲掉），各格、整张哪里不对
    private val typed = mutableStateMapOf<String, Map<String, String>>()
    private val errors = mutableStateMapOf<String, Map<String, String>>()
    private val bad = mutableStateMapOf<String, String>()

    /** 他自己收起、展开过的组 */
    private val groups = mutableStateMapOf<String, Boolean>()

    fun busy(id: String, item: String = "") = "$id\n$item" in busy

    fun press(button: ViewButton, item: String = "") {
        if (button.confirm != null) confirm = button to item else act(button, item)
    }

    private fun act(button: ViewButton, item: String) = during(button.id, item) {
        call { handle.act(button.text, button.id, item) }.fold(
            { if (it != null) desk.settle(button.text, it, onLeave) },
            { desk.fail(button.text, it.reason()) },
        )
    }

    private fun during(id: String, item: String, work: suspend () -> Unit) {
        val slot = "$id\n$item"
        if (slot in busy) return
        busy.add(slot)
        desk.scope.launch {
            work()
            busy.remove(slot)
        }
    }

    fun typedIn(key: String, form: ViewShape.Form): Map<String, String> = typedOf(form.cells) + typed[key].orEmpty()

    fun errorsIn(key: String): Map<String, String> = errors[key].orEmpty()

    /** 整张的：没填对、没交成的原因，插件说的对不上哪一格的。 */
    fun badIn(key: String, form: ViewShape.Form): String? =
        bad[key] ?: errors[key]?.entries?.firstOrNull { (id, _) -> form.cells.none { it.id == id } }?.value

    fun type(key: String, form: ViewShape.Form, next: Map<String, String>) {
        val changed = next.filter { (id, text) -> typedIn(key, form)[id] != text }
        typed[key] = typed[key].orEmpty() + changed
        errors[key] = errorsIn(key) - changed.keys
        bad.remove(key)
    }

    /** 交一张表单：收下了清空，不收的写各格的原因。交着的时候又改过的格子留着，不写原因。 */
    fun submit(key: String, form: ViewShape.Form) = during(form.id, "") {
        errors.remove(key)
        bad.remove(key)
        val sent = typedIn(key, form)
        call { handle.submit(form.submit, form.id, sent) }.fold(
            { done: WorkDone? ->
                if (done != null) {
                    val now = typed[key].orEmpty()
                    val since = now.filter { (id, text) -> sent[id] != text }
                    when {
                        done.errors.isNotEmpty() -> errors[key] = done.errors - since.keys
                        since.isEmpty() -> typed.remove(key)
                        else -> typed[key] = since
                    }
                    desk.settle(form.submit, done, onLeave)
                }
            },
            { bad[key] = it.reason() },
        )
    }

    fun shown(key: String, group: ViewShape.Group): Boolean = groups[key] ?: group.open

    fun toggle(key: String, group: ViewShape.Group) {
        groups[key] = !shown(key, group)
    }

    fun open(columns: List<ViewColumn>, row: ViewRow) {
        this.row = RowOpen(columns, row)
    }

    fun go(goes: ViewGoes) {
        when (goes) {
            is ViewGoes.Url -> desk.nav.open(LinkTarget.Url(goes.url, isLoopback(goes.url)))
            is ViewGoes.File -> desk.nav.openText(goes.path)
            is ViewGoes.Session -> desk.openSession(goes.session)
        }
    }

    /** 点了按钮先问的、点开的一行。`live`：点得了。 */
    @Composable
    fun Overlays(live: Boolean) {
        confirm?.let { (button, item) ->
            val ask = button.confirm ?: return@let
            Confirm(ask.title, ask.text, ask.button, danger = button.style == "danger", onDismiss = { confirm = null }) {
                confirm = null
                act(button, item)
            }
        }
        row?.let { open ->
            RowSheet(open, this, live) { row = null }
        }
    }
}

/** 画出来的一项（列表里滑到了才画）；`top` 是和上一项隔多远。 */
internal class Piece(val key: String, val kind: String, val top: Dp, val body: @Composable () -> Unit)

/** 一次画这么多行改动：一行一项太碎，整份一项又太长 */
private const val DIFF_ROWS = 40

/** 各块拆成一项项。`live`：点得了。 */
private fun MutableList<Piece>.addBlocks(blocks: List<ViewBlock>, ui: ViewUi, live: Boolean, path: String) {
    blocks.forEachIndexed { at, block ->
        // 编号可能重：带上第几块
        val key = "$path/$at:${block.key}"
        fun one(kind: String, top: Dp = 12.dp, body: @Composable () -> Unit) = add(Piece(key, kind, top, body))
        when (val shape = block.what) {
            is ViewShape.Text -> mdBlocks(shape.text).forEachIndexed { index, md ->
                add(Piece("$key/$index", "text", if (index == 0) 12.dp else 8.dp) { SelectableBlock(md) })
            }
            is ViewShape.Plain -> one("plain") {
                SelectionContainer { Text(shape.text, color = kuai.mute, fontSize = 14.5.sp, lineHeight = 21.sp) }
            }
            is ViewShape.Code -> one("code") {
                Box {
                    CodeBox(shape.text)
                    Box(Modifier.align(Alignment.TopEnd).padding(2.dp).background(kuai.surf, CircleShape)) { CopyButton(shape.text) }
                }
            }
            is ViewShape.Diff -> shape.files.forEachIndexed { index, file -> addDiff("$key/$index", file) }
            is ViewShape.Image -> one("image") { HostImage(ui, shape.path, shape.alt) }
            is ViewShape.Table -> {
                shape.rows.forEachIndexed { index, row ->
                    add(
                        Piece("$key/$index", "row", if (index == 0) 12.dp else 0.dp) {
                            CardPart(index == 0, index == shape.rows.lastIndex) { TableRow(shape.columns, row) { ui.open(shape.columns, row) } }
                        },
                    )
                }
                if (shape.none.isNotEmpty()) one("none") { CardPart(first = true, last = true) { NoneLine(shape.none) } }
            }
            is ViewShape.Pairs -> one("pairs") {
                Column {
                    shape.pairs.forEachIndexed { index, pair ->
                        CardPart(index == 0, index == shape.pairs.lastIndex) { PairRow(pair.name, pair.value) }
                    }
                }
            }
            is ViewShape.Items -> {
                // 有一项带图标、状态的，都空出那一格：标题对齐
                val lead = shape.items.any { it.icon.isNotEmpty() || it.status.isNotEmpty() }
                shape.items.forEachIndexed { index, item ->
                    add(
                        Piece("$key/$index", "item", if (index == 0) 12.dp else 0.dp) {
                            CardPart(index == 0, index == shape.items.lastIndex, if (lead) 48.dp else 16.dp) {
                                ItemRow(item, lead, onClick = item.goes?.let { goes -> { ui.go(goes) } })
                            }
                        },
                    )
                }
                if (shape.none.isNotEmpty()) one("none") { CardPart(first = true, last = true) { NoneLine(shape.none) } }
            }
            is ViewShape.Form -> one("form", top = 2.dp) { FormBlock(key, shape, ui, live) }
            is ViewShape.Buttons -> one("buttons") { ButtonRows(shape.buttons, ui, live) }
            is ViewShape.Progress -> one("progress") { ProgressLine(shape.progress) }
            is ViewShape.Group -> {
                val open = ui.shown(key, shape)
                one("group", top = 14.dp) { GroupHead(shape.title, open) { ui.toggle(key, shape) } }
                if (open) addBlocks(shape.blocks, ui, live, key)
            }
        }
    }
}

private fun MutableList<Piece>.addDiff(key: String, file: FileView) {
    add(Piece(key, "file", 12.dp) { DiffHead(file) })
    val digits = digitsOf(file.lines)
    val parts = file.lines.chunked(DIFF_ROWS)
    parts.forEachIndexed { index, lines ->
        add(
            Piece("$key/$index", "diff", if (index == 0) 6.dp else 0.dp) {
                val round = 10.dp
                val (top, bottom) = (if (index == 0) round else 0.dp) to (if (index == parts.lastIndex) round else 0.dp)
                Column(
                    Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(top, top, bottom, bottom))
                        .background(kuai.surf)
                        .padding(top = if (index == 0) 6.dp else 0.dp, bottom = if (index == parts.lastIndex) 6.dp else 0.dp),
                ) { lines.forEach { DiffRow(it, digits, size = 12.sp) } }
            },
        )
    }
    if (file.more > 0u) {
        add(
            Piece("$key/more", "more", 4.dp) {
                Text(stringResource(R.string.more_lines, file.more.toInt()), color = kuai.mute, fontSize = 12.sp, modifier = Modifier.padding(start = 10.dp))
            },
        )
    }
}

/** 一份内容：各块从上往下排。`live` 为假时变淡、点不了；`head` 排在最前面。 */
@Composable
internal fun ViewBlocks(
    ui: ViewUi,
    blocks: List<ViewBlock>,
    live: Boolean,
    modifier: Modifier,
    list: LazyListState,
    padding: PaddingValues,
) {
    val pieces = buildList { addBlocks(blocks, ui, live, "") }
    LazyColumn(modifier.alpha(if (live) 1f else 0.5f), state = list, contentPadding = padding) {
        items(pieces, key = { it.key }, contentType = { it.kind }) { piece ->
            Box(Modifier.fillMaxWidth().padding(top = piece.top)) { piece.body() }
        }
    }
}

/** 卡片里的一行：几行连成一张，头一行、末一行圆角，中间一条线从 `inset` 开始。 */
@Composable
internal fun CardPart(first: Boolean, last: Boolean, inset: Dp = 16.dp, content: @Composable () -> Unit) {
    val p = kuai
    val (top, bottom) = (if (first) 16.dp else 0.dp) to (if (last) 16.dp else 0.dp)
    Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(top, top, bottom, bottom)).background(p.surf)) {
        if (!first) Box(Modifier.fillMaxWidth().padding(start = inset).height(1.dp).background(p.line))
        content()
    }
}

@Composable
private fun NoneLine(text: String) {
    Text(
        text,
        color = kuai.mute,
        fontSize = 14.5.sp,
        textAlign = TextAlign.Center,
        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 18.dp),
    )
}

/** 表格的一行：头一格是标题，别的连成小字；点开看全各格，行里的按钮也在里面。 */
@Composable
private fun TableRow(columns: List<ViewColumn>, row: ViewRow, onClick: () -> Unit) {
    val p = kuai
    val rest = row.cells.drop(1).filter { it.isNotBlank() }.joinToString(" · ")
    Row(
        Modifier
            .fillMaxWidth()
            .clickable(enabled = columns.size > 1 || row.buttons.isNotEmpty(), onClick = onClick)
            .heightIn(min = 54.dp)
            .padding(start = 16.dp, end = 14.dp, top = 8.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Column(Modifier.weight(1f)) {
            Text(row.cells.firstOrNull().orEmpty(), color = p.fg, fontSize = 15.5.sp, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (rest.isNotEmpty()) Text(rest, color = p.mute, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        if (row.buttons.isNotEmpty()) Ico(R.drawable.ic_ellipsis_vertical, p.dim, size = 18.dp)
    }
}

/** 点开的一行：各列的名字和值，下面是这一行的按钮。 */
@Composable
private fun RowSheet(open: RowOpen, ui: ViewUi, live: Boolean, onDismiss: () -> Unit) {
    val p = kuai
    val cells = open.columns.zip(open.row.cells).drop(1).filter { (_, cell) -> cell.isNotBlank() }
    PickSheet(open.row.cells.firstOrNull().orEmpty(), onDismiss) {
        Column(Modifier.verticalScroll(rememberScrollState())) {
            cells.forEach { (column, cell) -> PairRow(column.name, cell) }
            if (cells.isNotEmpty() && open.row.buttons.isNotEmpty()) MenuSep()
            open.row.buttons.forEach { button ->
                val busy = ui.busy(button.id, open.row.id)
                Row(
                    Modifier
                        .fillMaxWidth()
                        .alpha(if (live) 1f else 0.5f)
                        .clickable(enabled = live && !busy) {
                            onDismiss()
                            ui.press(button, open.row.id)
                        }
                        .heightIn(min = 54.dp)
                        .padding(horizontal = 16.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    val color = when (button.style) {
                        "danger" -> p.red
                        "primary" -> p.accText
                        else -> p.fg
                    }
                    Text(button.text, color = color, fontSize = 16.sp, modifier = Modifier.weight(1f))
                    if (busy) Spinner(16.dp)
                }
            }
        }
    }
}

/** 名称和值：值靠右，长的折行，能选中复制。 */
@Composable
private fun PairRow(name: String, value: String) {
    val p = kuai
    Row(
        Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 13.dp),
        horizontalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        Text(name, color = p.mute, fontSize = 14.5.sp, lineHeight = 21.sp, modifier = Modifier.widthIn(min = 84.dp, max = 140.dp))
        SelectionContainer(Modifier.weight(1f)) {
            Text(value, color = p.fg, fontSize = 15.sp, lineHeight = 21.sp, textAlign = TextAlign.End, modifier = Modifier.fillMaxWidth())
        }
    }
}

/** 状态的点；没有的不画。 */
@Composable
internal fun StatusDot(status: String, label: String) {
    val p = kuai
    val color = when (status) {
        "ok" -> p.green
        "busy" -> p.accText
        "warn" -> p.wait
        "error" -> p.red
        else -> return
    }
    Box(Modifier.size(8.dp).background(color, CircleShape).semantics { contentDescription = label })
}

/** 列表的一项：图标或状态的点、标题、小字，点得了的右边一个箭头。 */
@Composable
private fun ItemRow(item: ViewItem, lead: Boolean, onClick: (() -> Unit)?) {
    val p = kuai
    Row(
        Modifier
            .fillMaxWidth()
            .clickable(enabled = onClick != null) { onClick?.invoke() }
            .heightIn(min = 54.dp)
            .padding(start = 16.dp, end = 14.dp, top = 8.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        if (lead) {
            Box(Modifier.width(20.dp), contentAlignment = Alignment.Center) {
                if (item.icon.isNotEmpty()) Ico(PLUGIN_ICONS[item.icon] ?: R.drawable.ic_package, p.mute, size = 18.dp) else StatusDot(item.status, item.state)
            }
        }
        Column(Modifier.weight(1f)) {
            Text(item.text, color = p.fg, fontSize = 15.5.sp, fontWeight = FontWeight.Medium, maxLines = 2, overflow = TextOverflow.Ellipsis)
            if (item.detail.isNotEmpty()) Text(item.detail, color = p.mute, fontSize = 13.sp, maxLines = 2, overflow = TextOverflow.Ellipsis)
        }
        if (item.icon.isNotEmpty()) StatusDot(item.status, item.state)
        item.goes?.let { Ico(if (it is ViewGoes.Url) R.drawable.ic_external_link else R.drawable.ic_chevron_right, p.dim, size = 17.dp) }
    }
}

@Composable
private fun GroupHead(title: String, open: Boolean, onClick: () -> Unit) {
    val p = kuai
    Row(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).clickable(onClick = onClick).heightIn(min = 40.dp).padding(horizontal = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Ico(if (open) R.drawable.ic_chevron_down else R.drawable.ic_chevron_right, p.mute, size = 16.dp)
        Text(title, color = p.fg, fontSize = 15.5.sp, fontWeight = FontWeight.SemiBold)
    }
}

/** 一个文件的改动上面：文件名、加减了几行。 */
@Composable
private fun DiffHead(file: FileView) {
    val p = kuai
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Ico(R.drawable.ic_file_diff, p.mute, size = 16.dp)
        Text(
            file.path.ifEmpty { stringResource(R.string.changes) },
            color = p.fg,
            fontSize = 13.sp,
            fontFamily = if (file.path.isEmpty()) null else FontFamily.Monospace,
            maxLines = 1,
            overflow = TextOverflow.StartEllipsis,
            modifier = Modifier.weight(1f),
        )
        if (file.added > 0u) Text("+${file.added}", color = p.green, fontSize = 12.5.sp, fontFamily = FontFamily.Monospace)
        if (file.removed > 0u) Text("−${file.removed}", color = p.red, fontSize = 12.5.sp, fontFamily = FontFamily.Monospace)
    }
}

/** 主机上的一张图（`path` 是完整路径），点开单独看。 */
@Composable
private fun HostImage(ui: ViewUi, path: String, alt: String) {
    val p = kuai
    val file = remember(path) {
        val cut = path.lastIndexOfAny(charArrayOf('/', '\\'))
        val dir = path.take(cut.coerceAtLeast(0)).ifEmpty { "/" }
        fileAt(if (dir.endsWith(":")) "$dir\\" else dir, path.substring(cut + 1))
    }
    var image by remember(path) { mutableStateOf<ImageBitmap?>(null) }
    var error by remember(path) { mutableStateOf<String?>(null) }
    val broken = stringResource(R.string.image_failed)
    LaunchedEffect(path) {
        val desk = ui.desk
        call {
            val blob = desk.core.readBlob(desk.host, file.root, file.path, BLOB_MAX)
            if (blob.tooBig) null else decodeImage(blob.bytes, 2000)?.first?.asImageBitmap()
        }.fold({ if (it == null) error = broken else image = it }, { error = it.reason() })
    }
    Column {
        val shown = image
        val why = error
        when {
            shown != null -> Image(
                shown,
                contentDescription = alt,
                contentScale = ContentScale.FillWidth,
                modifier = Modifier
                    .widthIn(max = with(LocalDensity.current) { shown.width.toDp() })
                    .fillMaxWidth()
                    .aspectRatio(shown.width.toFloat() / shown.height)
                    .clip(RoundedCornerShape(10.dp))
                    .clickable { ui.desk.nav.push(FilePage.View(file)) },
            )
            why != null -> Text(stringResource(R.string.read_failed, why), color = p.mute, fontSize = 13.5.sp)
            else -> Box(Modifier.fillMaxWidth().height(120.dp).clip(RoundedCornerShape(10.dp)).background(p.surf), contentAlignment = Alignment.Center) {
                Spinner(18.dp)
            }
        }
        if (alt.isNotEmpty()) Text(alt, color = p.mute, fontSize = 13.sp, modifier = Modifier.padding(top = 6.dp))
    }
}

/** 一张表单；只有一格的，按钮接在它右边。 */
@Composable
private fun FormBlock(key: String, form: ViewShape.Form, ui: ViewUi, live: Boolean) {
    val typed = ui.typedIn(key, form)
    val side = remember(ui) { FormSide(ui.desk.core, ui.desk.host, refs = true) }
    val send = { ui.submit(key, form) }
    val fields: @Composable () -> Unit = {
        PluginForm(form.cells, typed, ui.errorsIn(key), side) { ui.type(key, form, it) }
    }
    val button = ViewButton(form.id, form.submit, "primary", null)
    Column {
        // 字放得很大时一行放不下
        val beside = form.single && LocalDensity.current.fontScale <= 1.3f && form.cells.all { it.hint.isEmpty() && it.kind != "secret" && it.kind != "bool" }
        if (beside && ui.errorsIn(key).isEmpty()) {
            Row(verticalAlignment = Alignment.Bottom, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Box(Modifier.weight(1f)) { fields() }
                ViewPress(button, ui.busy(form.id), live, Modifier.widthIn(min = 72.dp), height = 50.dp, onClick = send)
            }
        } else {
            fields()
            Spacer(Modifier.height(14.dp))
            ViewPress(button, ui.busy(form.id), live, Modifier.fillMaxWidth(), onClick = send)
        }
        ui.badIn(key, form)?.let {
            Text(it, color = kuai.red, fontSize = 13.sp, lineHeight = 19.sp, modifier = Modifier.padding(start = 4.dp, top = 8.dp))
        }
    }
}

/** 一排按钮：各占一样宽，两个一排（三个的短字放得下一排）；竖屏上字放得很大时一个一排。 */
@Composable
internal fun ButtonRows(buttons: List<ViewButton>, ui: ViewUi, live: Boolean, height: Dp = 48.dp) {
    val large = LocalDensity.current.fontScale > 1.3f && !isLandscape()
    val short = buttons.all { it.text.length <= 6 }
    val count = if (large) 1 else if (buttons.size == 3 && short) 3 else 2
    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        buttons.chunked(count).forEach { row ->
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                row.forEach { button -> ViewPress(button, ui.busy(button.id), live, Modifier.weight(1f), height) { ui.press(button) } }
            }
        }
    }
}

@Composable
private fun ViewPress(button: ViewButton, busy: Boolean, live: Boolean, modifier: Modifier, height: Dp = 48.dp, onClick: () -> Unit) {
    val p = kuai
    val shape = RoundedCornerShape(14.dp)
    val main = button.style == "primary"
    val ink = when {
        main -> p.onAcc
        button.style == "danger" -> p.red
        else -> p.fg
    }
    Row(
        modifier
            .heightIn(min = height)
            .then(if (main && live) Modifier.shadow(6.dp, shape, ambientColor = p.accGlow, spotColor = p.accGlow) else Modifier)
            .clip(shape)
            .background(if (main) Brush.verticalGradient(listOf(p.accHigh, p.accFill)) else Brush.verticalGradient(listOf(p.surf, p.surf)))
            .clickable(enabled = live && !busy, onClick = onClick)
            .padding(horizontal = 14.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.Center,
    ) {
        if (busy) {
            Spinner(16.dp)
            Spacer(Modifier.width(8.dp))
        }
        Text(button.text, color = ink, fontSize = 15.sp, fontWeight = FontWeight.SemiBold, textAlign = TextAlign.Center, maxLines = 2, overflow = TextOverflow.Ellipsis)
    }
}
