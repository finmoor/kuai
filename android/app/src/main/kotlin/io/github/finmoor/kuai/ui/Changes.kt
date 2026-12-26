package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.Kuai
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.ChangeKind
import io.github.finmoor.kuai.core.ChangedView
import io.github.finmoor.kuai.core.ChangesView
import io.github.finmoor.kuai.core.CommandOn
import io.github.finmoor.kuai.core.CommandPlace
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.FileDiff
import io.github.finmoor.kuai.core.PreviewDiffView
import io.github.finmoor.kuai.front.DiffKind
import io.github.finmoor.kuai.front.DiffLine

/** 加载中、出错、有结果。 */
private sealed class Load<out T> {
    data object Busy : Load<Nothing>()
    data class Failed(val reason: String) : Load<Nothing>()
    data class Done<T>(val value: T) : Load<T>()
}

private fun kindIcon(kind: ChangeKind): Int = when (kind) {
    ChangeKind.ADDED, ChangeKind.UNTRACKED -> R.drawable.ic_file_plus
    ChangeKind.DELETED -> R.drawable.ic_file_minus
    ChangeKind.RENAMED -> R.drawable.ic_arrow_right_left
    ChangeKind.CONFLICTED -> R.drawable.ic_triangle_alert
    ChangeKind.MODIFIED -> R.drawable.ic_file_diff
}

@Composable
internal fun RefreshButton(busy: Boolean = false, onClick: () -> Unit) =
    BarButton(R.drawable.ic_refresh_cw, stringResource(R.string.refresh), busy = busy, onClick = onClick)

/** 查看改动（只读）：会话所在仓库没提交的改动，和 HEAD 比；上面是当前分支的合并请求。`name` 是仓库的名字。 */
@Composable
fun ChangesScreen(core: Core, host: String, dir: String, name: String, onBack: () -> Unit, onFile: (ChangedView) -> Unit) {
    BackHandler(onBack = onBack)
    var round by remember { mutableIntStateOf(0) }
    var load by remember(dir) { mutableStateOf<Load<ChangesView>>(Load.Busy) }
    // 点了刷新：列表留着，图标换成筷子
    var again by remember(dir) { mutableStateOf(false) }
    LaunchedEffect(dir, round) {
        if (load !is Load.Done) load = Load.Busy
        load = call { core.repoChanges(host, dir) }.fold({ Load.Done(it) }, { Load.Failed(it.reason()) })
        again = false
    }
    val view = (load as? Load.Done)?.value
    val commands = rememberCommands(core, host, CommandPlace.REPO)
    var more by remember { mutableStateOf(false) }
    var held by remember { mutableStateOf<ChangedView?>(null) }
    val sub = listOf(name, view?.branch.orEmpty()).filter { it.isNotEmpty() }.joinToString(" · ")
    val feed = rememberForge(core, host, dir)
    val turn by feed.turn.collectAsState()
    val strip = remember(feed, turn) { feed.forge.strip(zoneMinutes()) }
    // 换了分支、又改了文件：读到新的再换掉
    val moved = remember(feed, turn) { feed.forge.moved() }
    val from = remember(feed) { moved }
    LaunchedEffect(feed, moved) {
        if (moved != from) call { core.repoChanges(host, dir) }.onSuccess { load = Load.Done(it) }
    }
    // 点进去看着的：合并请求的编号、提交
    var request by rememberSaveable(dir) { mutableStateOf<List<String>?>(null) }
    request?.let { (id, commit) ->
        RequestScreen(feed, name, id, commit) { request = null }
        return
    }
    Page(
        head = {
            TopBar(stringResource(R.string.changes), onBack, sub = sub) {
                RefreshButton(busy = again) {
                    again = true
                    round++
                    feed.forge.refresh()
                }
                if (view != null && commands.isNotEmpty()) BarButton(R.drawable.ic_ellipsis, stringResource(R.string.more)) { more = true }
            }
        },
    ) { pad ->
        when (val now = load) {
            is Load.Busy -> Below(pad) { Waiting(stringResource(R.string.reading)) }
            is Load.Failed -> Below(pad) { Empty(R.drawable.ic_triangle_alert, now.reason, action = stringResource(R.string.retry)) { round++ } }
            is Load.Done -> ChangesList(now.value, pad, onLong = { held = it }, onFile) {
                if (strip != null) RequestStrip(strip, onOpen = { request = listOf(strip.request, strip.commit) }) { feed.forge.refresh() }
            }
        }
    }
    if (more && view != null) RepoCommands(name, view.root, commands) { more = false }
    held?.let { ChangedSheet(core, host, it) { held = null } }
}

/** 长按一个改动的文件：复制路径，插件的命令（删掉了的没有）。 */
@Composable
private fun ChangedSheet(core: Core, host: String, file: ChangedView, onDismiss: () -> Unit) {
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    val commands = rememberCommands(core, host, CommandPlace.FILE)
    Sheet(onDismiss, baseName(file.path)) {
        PathLine(parentOf(file.path))
        MenuRow(R.drawable.ic_copy, stringResource(R.string.copy_path)) {
            copyText(clipboard, scope, file.full)
            onDismiss()
        }
        if (file.kind != ChangeKind.DELETED) {
            CommandRows(commands, onDismiss = onDismiss) { CommandOn.File(file.full, 0u, "") }
        }
    }
}

/** 顶上一行总数，下面当前分支的合并请求（`top`），再是各个文件：有冲突的在最前。 */
@Composable
private fun ChangesList(view: ChangesView, pad: PaddingValues, onLong: (ChangedView) -> Unit, onFile: (ChangedView) -> Unit, top: @Composable () -> Unit) {
    val files = remember(view) { view.files.sortedBy { it.kind != ChangeKind.CONFLICTED } }
    // 横屏时内容限宽居中，滑动仍是整个宽度
    BoxWithConstraints(Modifier.fillMaxSize()) {
        LazyColumn(Modifier.fillMaxSize(), contentPadding = pad.wideIn(maxWidth)) {
            if (files.isNotEmpty() || view.ahead > 0u) {
                item { ChangesSum(view) }
            }
            item { Box(Modifier.padding(bottom = 8.dp)) { top() } }
            if (files.isEmpty()) {
                item { Blank(R.drawable.ic_check, stringResource(R.string.no_changes)) }
                return@LazyColumn
            }
            items(files) { file -> FileLine(file, onLong = { onLong(file) }) { onFile(file) } }
            if (view.truncated) {
                item { SumLine { Sum(stringResource(R.string.files_truncated)) } }
            }
        }
    }
}

/** 「6 个文件 +56 −10 ↑2」。 */
@Composable
private fun ChangesSum(view: ChangesView) = SumLine {
    if (view.files.isNotEmpty()) {
        Text(
            pluralStringResource(R.plurals.files_count, view.files.size, view.files.size),
            color = kuai.fg,
            fontSize = 14.5.sp,
            lineHeight = 23.sp,
            fontWeight = FontWeight.SemiBold,
        )
        Counts(view.files.sumOf { it.added ?: 0u }, view.files.sumOf { it.removed ?: 0u })
    }
    if (view.ahead > 0u) {
        val said = pluralStringResource(R.plurals.unpushed, view.ahead.toInt(), view.ahead.toInt())
        // 没有改动时这一行只有它：写全
        if (view.files.isEmpty()) Sum(said) else Sum("↑${view.ahead}", modifier = Modifier.semantics { contentDescription = said })
    }
}

@Composable
private fun FileLine(file: ChangedView, onLong: () -> Unit, onClick: () -> Unit) {
    val p = kuai
    RowItem(
        baseName(file.path),
        sub = parentOf(file.path).ifEmpty { stringResource(R.string.root_dir) },
        size = 16.sp,
        lead = { Ico(kindIcon(file.kind), if (file.kind == ChangeKind.CONFLICTED) p.wait else p.mute, 20.dp) },
        onLong = onLong,
        onClick = onClick,
    ) {
        when (file.kind) {
            ChangeKind.UNTRACKED -> Tail(stringResource(R.string.untracked))
            ChangeKind.CONFLICTED -> Tail(stringResource(R.string.conflicted), p.wait)
            else -> Counts(file.added, file.removed)
        }
    }
}

/** 一个文件的对比：长行折行显示。 */
@Composable
fun DiffScreen(core: Core, host: String, dir: String, file: ChangedView, onBack: () -> Unit) {
    BackHandler(onBack = onBack)
    val app = LocalContext.current.applicationContext as Kuai
    val places by app.board.places.collectAsState()
    val untracked = file.kind == ChangeKind.UNTRACKED
    var load by remember(dir, file.path) { mutableStateOf<Load<FileDiff>>(Load.Busy) }
    var round by remember { mutableIntStateOf(0) }
    LaunchedEffect(dir, file.path, round) {
        load = call { core.fileDiff(host, dir, file.path, file.oldPath, untracked) }
            .fold({ Load.Done(it) }, { Load.Failed(it.reason()) })
    }
    // 插件能预览的另有一面，比两版的预览；有冲突的没有
    val face = remember(file, places[host]?.turn) {
        if (file.kind == ChangeKind.CONFLICTED) null else core.diffFace(host, file.path, file.oldPath)
    }
    val plain = (load as? Load.Done)?.value
    // 二进制的只有这一面
    val sided = face != null && plain != null && !plain.binary
    var chosen by remember(file.path) { mutableStateOf<Boolean?>(null) }
    val preview = face != null && (plain?.binary == true || (chosen ?: app.side("diff", face.extension) ?: face.first))
    var pair by remember(dir, file.path, face?.by) { mutableStateOf<Load<PreviewDiffView?>>(Load.Busy) }
    LaunchedEffect(dir, file.path, face?.by, preview, round) {
        if (!preview || (pair as? Load.Done)?.value?.bad == false) return@LaunchedEffect
        pair = Load.Busy
        pair = call { core.previewDiff(host, dir, file.path, file.oldPath, untracked) }.fold({ Load.Done(it) }, { Load.Failed(it.reason()) })
    }
    val compared = pair as? Load.Done
    // 插件刚停用了、认不出来的，照普通的改动看
    val now = if (preview && !(compared != null && compared.value == null)) pair else load
    val sum: @Composable () -> Unit = { DiffSum(file) }
    Page(
        head = { TopBar(baseName(file.path), onBack, sub = file.oldPath?.let { "$it → ${file.path}" } ?: parentOf(file.path).ifEmpty { stringResource(R.string.root_dir) }) },
        foot = if (!sided) null else ({
            val names = when (compared?.value?.grid ?: face.grid) {
                true -> listOf(stringResource(R.string.table), stringResource(R.string.as_text))
                false -> listOf(stringResource(R.string.preview), stringResource(R.string.source_file))
            }
            FootMiddle {
                Segments(names, if (preview) 0 else 1, glass = true) {
                    chosen = it == 0
                    app.setSide("diff", face.extension, it == 0)
                }
            }
        }),
    ) { pad ->
        when (now) {
            is Load.Busy -> Below(pad) { Waiting(stringResource(R.string.reading)) }
            is Load.Failed -> Below(pad) { Empty(R.drawable.ic_triangle_alert, now.reason, action = stringResource(R.string.retry)) { round++ } }
            is Load.Done -> when (val value = now.value) {
                is PreviewDiffView -> PreviewDiffBody(value, sided, pad, sum) { round++ }
                is FileDiff -> DiffLines(value, pad, sum)
                else -> {}
            }
        }
    }
}

/** 对比顶上的一行：增删的行数，未跟踪、有冲突的写明。 */
@Composable
private fun DiffSum(file: ChangedView) {
    val said = when (file.kind) {
        ChangeKind.UNTRACKED -> stringResource(R.string.untracked)
        ChangeKind.CONFLICTED -> stringResource(R.string.conflicted)
        else -> ""
    }
    if (said.isEmpty() && (file.added ?: 0u) == 0u && (file.removed ?: 0u) == 0u) return
    SumLine {
        Counts(file.added, file.removed)
        Sum(said, if (file.kind == ChangeKind.CONFLICTED) kuai.wait else kuai.mute)
    }
}

/** 普通的改动；`top` 是它上面的几行。 */
@Composable
internal fun DiffLines(diff: FileDiff, pad: PaddingValues, top: @Composable () -> Unit) {
    val none = diff.binary || diff.lines.isEmpty()
    val digits = remember(diff) { digitsOf(diff.lines) }
    LazyColumn(Modifier.fillMaxSize(), contentPadding = pad) {
        item { Box(Modifier.wide()) { top() } }
        if (none) item { Blank(R.drawable.ic_file, stringResource(if (diff.binary) R.string.binary_file else R.string.no_diff)) }
        items(diff.lines) { line -> DiffRow(line, digits) }
        if (diff.truncated) item { SumLine(Modifier.wide()) { Sum(stringResource(R.string.diff_truncated)) } }
    }
}

/** 行号最多几位：这份对比里没有行号的是 0。 */
fun digitsOf(lines: List<DiffLine>): Int = lines.maxOfOrNull { it.no }?.takeIf { it > 0u }?.toString()?.length ?: 0

/**
 * 对比的一行，照原型：行号、增删记号、正文（长行折行），加的、删的整行带底色；段头是一行
 * `@@ … @@`。`digits` 见 [digitsOf]，各行补齐到同样几位，行号列才对得齐。
 */
@Composable
fun DiffRow(line: DiffLine, digits: Int, size: TextUnit = 12.5.sp) {
    val p = kuai
    val height = size * 1.68f
    if (line.kind == DiffKind.HUNK) {
        Text(
            line.text,
            color = p.mute,
            fontSize = size,
            lineHeight = height,
            fontFamily = FontFamily.Monospace,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.fillMaxWidth().padding(start = 14.dp, end = 14.dp, top = 10.dp, bottom = 4.dp),
        )
        return
    }
    val (mark, bg, sign) = when (line.kind) {
        DiffKind.ADD -> Triple("+", p.add, p.ga)
        DiffKind.REMOVE -> Triple("−", p.del, p.gd)
        DiffKind.GAP -> Triple("⋯", Color.Transparent, p.mute)
        else -> Triple(" ", Color.Transparent, p.mute)
    }
    Row(Modifier.fillMaxWidth().background(bg).padding(start = 12.dp, end = 14.dp)) {
        if (digits > 0) {
            Text(
                (if (line.no > 0u) line.no.toString() else "").padStart(digits),
                color = p.dim,
                fontSize = size * 0.92f,
                lineHeight = height,
                fontFamily = FontFamily.Monospace,
                softWrap = false,
                modifier = Modifier.alignByBaseline().padding(end = 8.dp),
            )
        }
        Text(
            mark,
            color = sign,
            fontSize = size,
            lineHeight = height,
            fontFamily = FontFamily.Monospace,
            modifier = Modifier.alignByBaseline().width(14.dp),
        )
        Text(
            line.text,
            color = if (line.kind == DiffKind.GAP) p.mute else p.fg,
            fontSize = size,
            lineHeight = height,
            fontFamily = FontFamily.Monospace,
            modifier = Modifier.alignByBaseline().weight(1f),
        )
    }
}
