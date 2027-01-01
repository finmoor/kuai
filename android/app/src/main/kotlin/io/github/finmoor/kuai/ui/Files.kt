package io.github.finmoor.kuai.ui

import android.content.ClipData
import android.content.Context
import android.content.Intent
import android.os.PersistableBundle
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.ClipEntry
import androidx.compose.ui.platform.Clipboard
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.UriHandler
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.FileProvider
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.DirRow
import io.github.finmoor.kuai.core.FileKind
import io.github.finmoor.kuai.core.FileRef
import io.github.finmoor.kuai.core.FoundRow
import io.github.finmoor.kuai.core.HostView
import io.github.finmoor.kuai.core.LinkTarget
import io.github.finmoor.kuai.core.MentionAct
import io.github.finmoor.kuai.core.MentionsView
import io.github.finmoor.kuai.core.TermLink
import io.github.finmoor.kuai.core.fileAt
import io.github.finmoor.kuai.core.fileKind
import io.github.finmoor.kuai.core.mimeOf
import io.github.finmoor.kuai.core.recorded
import io.github.finmoor.kuai.core.rootLabel
import io.github.finmoor.kuai.front.ChatRow
import io.github.finmoor.kuai.front.ImageRef
import io.github.finmoor.kuai.front.SentView
import java.io.File
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** 查看页、网页怎么排版：自动（比屏幕宽时缩到一屏）、按手机屏幕宽、按电脑（1280）。 */
internal enum class PageWidth { AUTO, PHONE, DESKTOP }

/** 会话中叠在上面的一页。各页的状态存在这里：上面再叠一页、关掉回来时照旧。 */
internal sealed class FilePage {
    /** 查看一个文件。`source`：网页、Markdown 看源码；`wrap` 为空时按文件定（行太长的默认换行）。 */
    class View(val file: FileRef) : FilePage() {
        var width by mutableStateOf(PageWidth.AUTO)
        var source by mutableStateOf(false)

        /** 能当文字看、插件又能预览的看哪一面；没切过是空的 */
        var preview by mutableStateOf<Boolean?>(null)
        var wrap by mutableStateOf<Boolean?>(null)
        val list = LazyListState()
        val scroll = ScrollState(0)
    }

    /** 浏览读取范围 `root`（名字 `name`），从 `start` 这一层开始。`history` 是点进来以前在的那几层。 */
    class Browse(val root: String, val name: String, val start: String) : FilePage() {
        var dir by mutableStateOf(start)
        val history = mutableStateListOf<String>()
        var query by mutableStateOf("")
        var ignored by mutableStateOf(false)
        private val lists = HashMap<String, LazyListState>()
        fun listOf(dir: String): LazyListState = lists.getOrPut(dir) { LazyListState() }
    }

    /** 主机上的本机网址：经主机转发到手机上打开。 */
    class Web(val url: String) : FilePage() {
        var width by mutableStateOf(PageWidth.AUTO)
    }

    /** 对话里的几张图，从第 [start] 张看起，左右滑动换。 */
    class Shot(val shots: Shots, val images: List<ImageRef>, val start: Int) : FilePage()

    /** 主机上没有（`reason` 不为空是没查成的原因）。 */
    class Missing(val shown: String, val reason: String?) : FilePage()
}

/**
 * 会话中打开文件、网址：会话页给出（[LocalFileNav]），对话里的链接、步骤里的文件名、终端里长按的路径
 * 都经它。路径要问主机在哪，查到了叠一页上去；不是主机上本机地址的网址交给浏览器。
 *
 * `place` 是哪个会话，或者只看的记录：归档的（`archive:` 加编号）、定时任务的运行（`run:` 加编号）、外部对话（`dir:`
 * 加目录）。
 */
internal class FileNav(
    val core: Core,
    val host: String,
    val hostName: String,
    val place: String,
    val scope: CoroutineScope,
    private val context: Context,
) {
    /** 插件的命令对着哪个会话；只看的记录没有 */
    val session = if (recorded(place)) "" else place
    val pages = mutableStateListOf<FilePage>()

    /** 点了插件认的链接：交给它 */
    var desk: PluginDesk? = null
    private var resolving = false

    fun push(page: FilePage) {
        pages.add(page)
    }

    fun pop() {
        if (pages.isNotEmpty()) pages.removeAt(pages.lastIndex)
    }

    /** 回复里点的链接（改写出的 `kuai:` 地址，或回复自己写的）。 */
    fun openLink(url: String) = resolve(url) { core.resolveLink(host, place, url) }

    /** 步骤、终端里写的路径或网址。 */
    fun openText(raw: String) = resolve(raw) { core.resolveText(host, place, raw) }

    private fun resolve(shown: String, block: () -> LinkTarget) {
        if (resolving) return
        resolving = true
        scope.launch {
            call(block).fold({ open(it) }, { push(FilePage.Missing(shown, it.reason())) })
            resolving = false
        }
    }

    fun open(target: LinkTarget) {
        when (target) {
            is LinkTarget.File -> push(FilePage.View(target.file))
            is LinkTarget.Dir -> push(FilePage.Browse(target.file.root, rootLabel(target.file.root), target.file.path))
            is LinkTarget.Url -> if (target.local) push(FilePage.Web(target.url)) else openUrl(context, target.url)
            is LinkTarget.Rule -> desk?.run(target.rule.name) { core.openRule(host, place, target.rule) }
            is LinkTarget.Missing -> push(FilePage.Missing(target.shown, null))
        }
    }

    /** 浏览会话所在的目录。 */
    fun browse() {
        scope.launch {
            call { core.browseStart(host, place) }.fold(
                { push(FilePage.Browse(it.root, it.name, it.dir)) },
                { push(FilePage.Missing("", it.reason())) },
            )
        }
    }
}

internal val LocalFileNav = staticCompositionLocalOf<FileNav?> { null }

/** `place` 见 [FileNav]。 */
@Composable
internal fun rememberFileNav(core: Core, host: HostView, place: String): FileNav = rememberFileNav(core, host.id, host.name, place)

@Composable
internal fun rememberFileNav(core: Core, host: String, name: String, place: String): FileNav {
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    val desk = LocalDesk.current
    val nav = remember(host, place) { FileNav(core, host, name, place, scope, context) }
    SideEffect { nav.desk = desk }
    return nav
}

/** 里面的对话、终端认链接：点了经 `nav` 打开，打开的页叠在最上面（下面的照常连着）；长按弹菜单。 */
@Composable
internal fun LinkHost(nav: FileNav, content: @Composable () -> Unit) {
    var held by remember(nav) { mutableStateOf<TermLink?>(null) }
    val hold = remember(nav) { { url: String -> held = nav.core.heldLink(nav.host, url) } }
    val links = remember(nav) { object : UriHandler { override fun openUri(uri: String) = nav.openLink(uri) } }
    CompositionLocalProvider(LocalFileNav provides nav, LocalUriHandler provides links, LocalLinkHold provides hold) {
        Box(Modifier.fillMaxSize()) {
            content()
            nav.pages.lastOrNull()?.let { FilePageHost(nav, it) }
        }
    }
    held?.let { PressSheet(nav, it) { held = null } }
}

/** 路径的最后一段。 */
internal fun baseName(path: String): String = path.trimEnd('/', '\\').substringAfterLast('/').substringAfterLast('\\')

/** 相对路径（`/` 分隔）的上一层；在最上面是空的。 */
internal fun parentOf(path: String): String = path.substringBeforeLast('/', "")

/** 字节数写短：「312 KB」「8.6 MB」。 */
internal fun sizeText(bytes: ULong): String {
    val n = bytes.toDouble()
    fun one(v: Double) = if (v < 10) String.format(java.util.Locale.ROOT, "%.1f", v) else v.toLong().toString()
    return when {
        n < 1024 -> "${bytes} B"
        n < 1024 * 1024 -> "${one(n / 1024)} KB"
        n < 1024.0 * 1024 * 1024 -> "${one(n / 1024 / 1024)} MB"
        else -> "${one(n / 1024 / 1024 / 1024)} GB"
    }
}

internal fun copyText(clipboard: Clipboard, scope: CoroutineScope, text: String) {
    scope.launch { clipboard.put(text) }
}

internal suspend fun Clipboard.put(text: String) =
    setClipEntry(ClipEntry(ClipData.newPlainText("Kuai", text)))

/** 同 [put]，密码：系统弹出的「已复制」里不显示内容（安卓 13 起）。 */
internal suspend fun Clipboard.putSecret(text: String) {
    val clip = ClipData.newPlainText("Kuai", text)
    clip.description.extras = PersistableBundle().apply { putBoolean("android.content.extra.IS_SENSITIVE", true) }
    setClipEntry(ClipEntry(clip))
}

/** 把主机上的文件存到手机的缓存里，交给系统的分享面板。 */
internal suspend fun shareFile(context: Context, core: Core, host: String, file: FileRef): Result<Unit> {
    val dir = File(context.cacheDir, "share")
    val dest = File(dir, baseName(file.path).ifEmpty { "file" })
    return call {
        dir.deleteRecursively()
        dir.mkdirs()
        core.saveFile(host, file.root, file.path, dest.path)
    }.map {
        val uri = FileProvider.getUriForFile(context, "${context.packageName}.files", dest)
        val send = Intent(Intent.ACTION_SEND)
            .setType(mimeOf(file.path))
            .putExtra(Intent.EXTRA_STREAM, uri)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        context.startActivity(Intent.createChooser(send, null))
    }
}

/** 文件的图标，按扩展名分几种。 */
internal fun fileIcon(name: String): Int {
    val ext = name.substringAfterLast('.', "").lowercase()
    return when {
        fileKind(name) == FileKind.IMAGE -> R.drawable.ic_image
        ext in setOf("md", "markdown", "mdx", "txt", "pdf", "doc", "docx") -> R.drawable.ic_file_text
        ext in setOf("zip", "gz", "tgz", "7z", "rar", "tar") -> R.drawable.ic_file_archive
        ext in CODE_EXTS -> R.drawable.ic_file_code
        else -> R.drawable.ic_file
    }
}

private val CODE_EXTS = setOf(
    "kt", "kts", "rs", "ts", "tsx", "js", "jsx", "mjs", "py", "go", "java", "swift", "c", "h", "cpp", "hpp", "cs", "rb", "php",
    "sh", "ps1", "vue", "svelte", "dart", "lua", "zig", "html", "htm", "css", "json", "toml", "yaml", "yml", "xml", "sql",
)

/** 一行文件、目录：右边是 `note`，忽略的（`dimmed`）淡一档。 */
@Composable
private fun FileLine(name: String, sub: String, dir: Boolean, note: String = "", dimmed: Boolean = false, onLong: (() -> Unit)? = null, onClick: () -> Unit) {
    RowItem(name, sub = sub, size = 16.sp, icon = if (dir) R.drawable.ic_folder else fileIcon(name), tint = kuai.icof, off = dimmed, onLong = onLong, onClick = onClick) { Tail(note) }
}

/** 对话里发来的一个文件，点开看。 */
@Composable
internal fun SentCard(file: SentView) {
    val p = kuai
    val links = LocalUriHandler.current
    Row(
        Modifier.fillMaxWidth().face(RoundedCornerShape(18.dp)).clickable { links.openUri(file.link) }.padding(horizontal = 16.dp, vertical = 12.dp),
        horizontalArrangement = Arrangement.spacedBy(14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Ico(fileIcon(file.name), p.icof, size = 22.dp)
        Column(Modifier.weight(1f)) {
            Text(file.name, color = p.fg, fontSize = 16.sp, lineHeight = 23.sp, maxLines = 2, overflow = TextOverflow.Ellipsis)
            if (file.note.isNotEmpty()) Text(file.note, color = p.mute, fontSize = 13.sp, lineHeight = 19.sp)
        }
    }
}

/** 写了一条项目记忆：点了看那一条。 */
@Composable
internal fun NotedLine(row: ChatRow.Noted) {
    val p = kuai
    val details = LocalDetails.current?.takeIf { it.ready }
    Row(
        Modifier.face(RoundedCornerShape(14.dp)).clickable(details != null) { details?.seeNote?.invoke(row.name) }.padding(horizontal = 14.dp, vertical = 10.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Ico(R.drawable.ic_brain, p.icof, size = 18.dp)
        Text(stringResource(R.string.mem_noted), color = p.mute, fontSize = 14.5.sp, lineHeight = 21.sp, maxLines = 1)
        Text(row.about, color = p.fg, fontSize = 14.5.sp, lineHeight = 21.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
    }
}

// ---------------- 文件和网址 ----------------

private fun actText(act: MentionAct): Int = when (act) {
    MentionAct.WRITE -> R.string.act_write
    MentionAct.EDIT -> R.string.act_edit
    MentionAct.MENTION -> R.string.act_mention
}

/** 「⋯」里的「文件和网址」：此会话写入、修改、提到的文件和网址（主机上确实在的，新的在前），底下是「浏览文件」。 */
@Composable
internal fun FilesSheet(nav: FileNav, session: String, onDismiss: () -> Unit) {
    val p = kuai
    val context = LocalContext.current
    var view by remember { mutableStateOf<MentionsView?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(session) {
        call { nav.core.sessionMentions(nav.host, session) }.fold({ view = it }, { error = it.reason() })
    }
    Sheet(onDismiss, stringResource(R.string.files_and_links), scroll = true) {
        Column {
            val now = view
            when {
                now == null && error == null -> Box(Modifier.fillMaxWidth().padding(vertical = 36.dp), contentAlignment = Alignment.Center) {
                    Sticks(20.dp)
                }
                now == null -> ErrorLine(error)
                now.files.isEmpty() && now.urls.isEmpty() -> Text(
                    stringResource(R.string.no_files),
                    color = p.mute,
                    textAlign = TextAlign.Center,
                    modifier = Modifier.fillMaxWidth().padding(vertical = 32.dp),
                )
                else -> {
                    if (now.urls.isNotEmpty()) {
                        SectionLabel(stringResource(R.string.links_group), first = true)
                        now.urls.forEach { row ->
                            val sub = listOf(if (row.local) stringResource(R.string.local_url) else "", atText(row.at))
                                .filter { it.isNotEmpty() }
                                .joinToString(" · ")
                            RowItem(row.shown, sub = sub, size = 16.sp, icon = if (row.local) R.drawable.ic_monitor else R.drawable.ic_globe, onClick = {
                                onDismiss()
                                if (row.local) nav.push(FilePage.Web(row.url)) else openUrl(context, row.url)
                            }) { if (!row.local) Glyph(R.drawable.ic_external_link) }
                        }
                    }
                    if (now.files.isNotEmpty()) {
                        SectionLabel(stringResource(R.string.files_group), first = now.urls.isEmpty())
                        now.files.forEach { row ->
                            val sub = listOf(row.place, atText(row.at)).filter { it.isNotEmpty() }.joinToString(" · ")
                            FileLine(row.name, sub, dir = false, note = stringResource(actText(row.act))) {
                                onDismiss()
                                nav.push(FilePage.View(row.file))
                            }
                        }
                    }
                }
            }
            MenuSep()
            MenuRow(R.drawable.ic_folder, stringResource(R.string.browse_files)) {
                onDismiss()
                nav.browse()
            }
        }
    }
}

/** 出现的时刻（毫秒）写短；不知道（终端里的字没有时刻）是空的。 */
@Composable
private fun atText(at: ULong): String = if (at == 0uL) "" else whenText(at / 1000u)

/** 主机上的本机地址（localhost、127.0.0.1、[::1]）。 */
internal fun isLoopback(url: String): Boolean {
    val rest = url.substringAfter("://", "")
    val host = if (rest.startsWith("[")) rest.substringBefore("]") + "]" else rest.substringBefore('/').substringBefore(':')
    return host.equals("localhost", ignoreCase = true) || host == "127.0.0.1" || host == "[::1]" || host == "0.0.0.0"
}

// ---------------- 叠在会话上的页 ----------------

/** 会话上叠着的最上面一页：盖住会话、挡住下面的点按。第一次叠上来时收起输入法。 */
@Composable
internal fun FilePageHost(nav: FileNav, page: FilePage) {
    val focus = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    LaunchedEffect(Unit) {
        focus.clearFocus()
        keyboard?.hide()
    }
    Box(
        Modifier
            .fillMaxSize()
            .background(kuai.bg)
            .clickable(interactionSource = remember { MutableInteractionSource() }, indication = null) {},
    ) {
        when (page) {
            is FilePage.View -> FileViewer(nav, page)
            is FilePage.Browse -> BrowseScreen(nav, page)
            is FilePage.Web -> WebScreen(nav, page)
            is FilePage.Shot -> ShotScreen(page, nav.hostName) { nav.pop() }
            is FilePage.Missing -> MissingScreen(nav, page)
        }
    }
}

/** 主机上没有：未找到文件（没查成写原因），可复制路径。 */
@Composable
private fun MissingScreen(nav: FileNav, page: FilePage.Missing) {
    BackHandler { nav.pop() }
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    Page(head = { TopBar(baseName(page.shown).ifEmpty { nav.hostName }, { nav.pop() }, sub = if (page.shown.isEmpty()) null else nav.hostName) }) { pad ->
        Below(pad) {
            if (page.reason != null) {
                Empty(R.drawable.ic_triangle_alert, page.reason)
            } else {
                Empty(
                    R.drawable.ic_file_x,
                    stringResource(R.string.file_missing),
                    stringResource(R.string.file_missing_body),
                    action = stringResource(R.string.copy_path),
                ) { copyText(clipboard, scope, page.shown) }
            }
        }
    }
}

// ---------------- 浏览文件 ----------------

private sealed class Listing {
    data object Busy : Listing()
    data class Failed(val reason: String) : Listing()
    data class Done(val rows: List<DirRow>) : Listing()
}

/**
 * 浏览读取范围：各层的路径，目录在前；忽略的文件默认不列，顶栏的眼睛打开后淡着列出。底下按名称搜索。返回：先清掉搜索的
 * 字；点进来的回到上一处；从中间一层直接打开的往上一层，到顶再关掉。
 */
@Composable
private fun BrowseScreen(nav: FileNav, page: FilePage.Browse) {
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    val keyboard = LocalSoftwareKeyboardController.current
    var held by remember { mutableStateOf<Held?>(null) }
    var round by remember { mutableIntStateOf(0) }
    fun go(dir: String) {
        if (dir == page.dir) return
        page.history.add(page.dir)
        page.dir = dir
    }
    val back = {
        when {
            page.query.isNotEmpty() -> page.query = ""
            page.history.isNotEmpty() -> page.dir = page.history.removeAt(page.history.lastIndex)
            page.dir.isNotEmpty() -> page.dir = parentOf(page.dir)
            else -> nav.pop()
        }
    }
    BackHandler(onBack = back)
    val dir = page.dir
    // 换一层时先转圈；同一层重试、刷新时留着原来的
    var listing by remember(dir) { mutableStateOf<Listing>(Listing.Busy) }
    LaunchedEffect(dir, round) {
        listing = call { nav.core.listDir(nav.host, page.root, dir) }.fold({ Listing.Done(it) }, { Listing.Failed(it.reason()) })
    }
    Page(
        head = {
            TopBar(baseName(dir).ifEmpty { page.name }, back, sub = nav.hostName) {
                BarButton(
                    if (page.ignored) R.drawable.ic_eye_off else R.drawable.ic_eye,
                    stringResource(if (page.ignored) R.string.hide_ignored else R.string.show_ignored),
                ) { page.ignored = !page.ignored }
                BarButton(R.drawable.ic_copy, stringResource(R.string.copy_path)) { copyText(clipboard, scope, fileAt(page.root, dir).full) }
            }
        },
        foot = {
            SearchField(page.query, stringResource(R.string.search_by_name), modifier = Modifier.wide(), glass = true, onDone = { keyboard?.hide() }) { page.query = it }
        },
    ) { pad ->
        if (page.query.isNotBlank()) {
            SearchResults(nav, page, page.query, pad) { held = it }
            return@Page
        }
        val top: @Composable () -> Unit = { if (dir.isNotEmpty()) Crumbs(page.name, dir) { go(it) } }
        when (val now = listing) {
            is Listing.Busy -> Below(pad) {
                top()
                Waiting(stringResource(R.string.reading))
            }
            is Listing.Failed -> Below(pad) {
                top()
                Empty(R.drawable.ic_triangle_alert, now.reason, action = stringResource(R.string.retry)) { round++ }
            }
            is Listing.Done -> BoxWithConstraints(Modifier.fillMaxSize()) {
                val rows = now.rows.filter { page.ignored || !it.ignored }
                LazyColumn(Modifier.fillMaxSize(), state = page.listOf(dir), contentPadding = pad.wideIn(maxWidth)) {
                    item(key = "/") { top() }
                    if (rows.isEmpty()) item(key = "//") { Blank(R.drawable.ic_folder, stringResource(R.string.no_files)) }
                    items(rows, key = { it.name }) { row ->
                        val path = if (dir.isEmpty()) row.name else "$dir/${row.name}"
                        DirLine(row, onLong = { held = Held(fileAt(page.root, path), row.dir, row.pack) }) {
                            if (row.dir || row.pack) go(path) else nav.push(FilePage.View(fileAt(page.root, path)))
                        }
                    }
                }
            }
        }
    }
    held?.let { one -> FileSheet(nav, one.file, one.dir, one.pack, onOpen = {
        held = null
        if (one.dir || one.pack) {
            page.query = ""
            go(one.file.path)
        } else {
            nav.push(FilePage.View(one.file))
        }
    }) { held = null } }
}

/** 长按着的一个文件、目录 */
private class Held(val file: FileRef, val dir: Boolean, val pack: Boolean)

/** 目录写有几项，文件写大小和时间。 */
@Composable
private fun DirLine(row: DirRow, onLong: () -> Unit, onClick: () -> Unit) {
    val time = if (row.mtime > 0u) whenText(row.mtime / 1000u) else ""
    val note = if (!row.dir) "" else if (row.count >= 0) pluralStringResource(R.plurals.items_count, row.count, row.count) else time
    val sub = if (row.dir) "" else listOf(sizeText(row.size), time).filter { it.isNotEmpty() }.joinToString(" · ")
    FileLine(row.name, sub, row.dir, note, dimmed = row.ignored, onLong = onLong, onClick = onClick)
}

/** 路径栏：范围的名字和各层，点了回到那一层；当前这层加粗。放不下时横着滑，停在最后。 */
@Composable
private fun Crumbs(rootName: String, dir: String, onGo: (String) -> Unit) {
    val p = kuai
    val parts = if (dir.isEmpty()) emptyList() else dir.split('/')
    val scroll = rememberScrollState()
    LaunchedEffect(dir) { scroll.scrollTo(scroll.maxValue) }
    Row(
        Modifier.fillMaxWidth().horizontalScroll(scroll).padding(start = 16.dp, end = 16.dp, bottom = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        val segs = listOf(rootName to "") + parts.mapIndexed { i, name -> name to parts.take(i + 1).joinToString("/") }
        segs.forEachIndexed { i, (name, path) ->
            if (i > 0) Text("›", color = p.dim, fontSize = 14.5.sp, modifier = Modifier.padding(horizontal = 1.dp))
            val current = i == segs.lastIndex
            Text(
                name,
                color = if (current) p.fg else p.mute,
                fontSize = 14.5.sp,
                fontWeight = if (current) FontWeight.Medium else null,
                maxLines = 1,
                modifier = Modifier
                    .clip(RoundedCornerShape(8.dp))
                    .then(if (current) Modifier else Modifier.clickable { onGo(path) })
                    .padding(horizontal = 8.dp, vertical = 6.dp),
            )
        }
    }
}

@Composable
private fun SearchResults(nav: FileNav, page: FilePage.Browse, query: String, pad: PaddingValues, onHold: (Held) -> Unit) {
    var found by remember { mutableStateOf<List<FoundRow>?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(query, page.ignored) {
        delay(250)
        call { nav.core.searchFiles(nav.host, page.root, query.trim(), page.ignored) }.fold(
            { found = it; error = null },
            { error = it.reason() },
        )
    }
    val rows = found
    when {
        error != null -> Below(pad) { ErrorLine(error) }
        rows == null -> Below(pad) { Waiting(stringResource(R.string.reading)) }
        rows.isEmpty() -> Below(pad) { Blank(R.drawable.ic_search, stringResource(R.string.no_match_files)) }
        else -> BoxWithConstraints(Modifier.fillMaxSize()) {
            LazyColumn(Modifier.fillMaxSize(), contentPadding = pad.wideIn(maxWidth)) {
                items(rows, key = { it.path }) { row ->
                    val hold = { onHold(Held(fileAt(page.root, row.path), row.isDir, row.pack)) }
                    FileLine(row.name, row.dir.ifEmpty { page.name }, row.isDir, onLong = hold) {
                        if (row.isDir || row.pack) {
                            page.query = ""
                            page.history.add(page.dir)
                            page.dir = row.path
                        } else {
                            nav.push(FilePage.View(fileAt(page.root, row.path)))
                        }
                    }
                }
            }
        }
    }
}
