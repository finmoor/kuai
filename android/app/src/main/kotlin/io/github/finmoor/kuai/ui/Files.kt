package io.github.finmoor.kuai.ui

import android.content.ClipData
import android.content.Context
import android.content.Intent
import android.os.PersistableBundle
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.TextAutoSize
import androidx.compose.foundation.verticalScroll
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
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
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
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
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
import io.github.finmoor.kuai.front.ImageRef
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
        var query by mutableStateOf<String?>(null)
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
internal fun rememberFileNav(core: Core, host: HostView, place: String): FileNav {
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    val desk = LocalDesk.current
    val nav = remember(host.id, place) { FileNav(core, host.id, host.name, place, scope, context) }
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

/** 文件前面的类型小块：扩展名，网页、图片、Markdown、代码各一种颜色；目录是文件夹。 */
@Composable
internal fun FileTile(name: String, dir: Boolean, size: Dp = 36.dp) {
    val p = kuai
    val shape = RoundedCornerShape(9.dp)
    if (dir) {
        Box(Modifier.size(size, size - 2.dp).background(p.wait.copy(alpha = 0.14f), shape), contentAlignment = Alignment.Center) {
            Ico(R.drawable.ic_folder, p.waitText, size = 18.dp)
        }
        return
    }
    val ext = name.substringAfterLast('.', "").lowercase()
    val (fg, bg) = tileColors(ext, p)
    Box(Modifier.size(size, size - 2.dp).background(bg, shape), contentAlignment = Alignment.Center) {
        if (ext.isEmpty() || ext.length > 4) {
            Ico(R.drawable.ic_file, fg, size = 18.dp)
        } else {
            // 系统字号调大时缩小到放得下
            Text(
                ext.uppercase(),
                color = fg,
                fontWeight = FontWeight.Bold,
                // 行高跟着字（默认的 24sp 在字号调大时比小块还高，字落到底下）
                lineHeight = 1.2.em,
                maxLines = 1,
                softWrap = false,
                autoSize = TextAutoSize.StepBased(minFontSize = 5.sp, maxFontSize = 9.sp, stepSize = 0.5.sp),
                modifier = Modifier.padding(horizontal = 3.dp),
            )
        }
    }
}

private val CODE_EXTS = setOf(
    "kt", "kts", "rs", "ts", "tsx", "js", "jsx", "mjs", "py", "go", "java", "swift", "c", "h", "cpp", "hpp", "cs", "rb", "php",
    "sh", "ps1", "vue", "svelte", "dart", "lua", "zig",
)

private fun tileColors(ext: String, p: Palette): Pair<Color, Color> {
    // 浅色主题用深一档的字
    fun pick(dark: Long, light: Long, alpha: Float, tint: Long) =
        Color(if (p.dark) dark else light) to Color(tint).copy(alpha = alpha)
    return when {
        ext == "html" || ext == "htm" -> pick(0xFFF09A5E, 0xFFC2621F, 0.16f, 0xFFF08C50)
        ext == "md" || ext == "markdown" || ext == "mdx" -> pick(0xFF80ABFF, 0xFF2F6FE0, 0.18f, 0xFF3B7BF6)
        fileKind("a.$ext") == FileKind.IMAGE -> pick(0xFF6FD184, 0xFF2E8B47, 0.15f, 0xFF58C26E)
        ext in CODE_EXTS -> pick(0xFFB79BF5, 0xFF7C4DDB, 0.18f, 0xFFA078F0)
        else -> p.mute to p.high
    }
}

/** 一行文件（或网址）：类型小块、名字、下面一行小字，右边可放图标。 */
@Composable
internal fun FileLine(
    lead: @Composable () -> Unit,
    name: String,
    sub: String,
    dimmed: Boolean = false,
    trailing: Int? = null,
    onLong: (() -> Unit)? = null,
    onClick: () -> Unit,
) {
    val p = kuai
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 56.dp)
            .combinedClickable(onLongClick = onLong, onClick = onClick)
            .padding(horizontal = 14.dp, vertical = 9.dp)
            .alpha(if (dimmed) 0.5f else 1f),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        lead()
        Column(Modifier.weight(1f)) {
            Text(name, color = p.fg, fontSize = 15.sp, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (sub.isNotEmpty()) {
                Text(sub, color = p.dim, fontSize = 12.5.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        if (trailing != null) Ico(trailing, p.dim, size = 18.dp)
    }
}

/** 卡片里两行之间的线：从文字那里开始。 */
@Composable
private fun Divider(start: Dp = 62.dp) {
    Box(Modifier.fillMaxWidth().padding(start = start).height(1.dp).background(kuai.line))
}

/** 顶栏上的圆形按钮（`dot`：右上角的小点，表示有更新）。 */
@Composable
internal fun BarButton(icon: Int, label: String, dot: Boolean = false, onClick: () -> Unit) {
    val p = kuai
    Box(
        Modifier.size(44.dp).clip(CircleShape).clickable(onClick = onClick).semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) {
        Ico(icon, p.fg, size = 21.dp)
        if (dot) {
            Box(
                Modifier
                    .align(Alignment.TopEnd)
                    .padding(top = 9.dp, end = 9.dp)
                    .size(9.dp)
                    .clip(CircleShape)
                    .background(p.bg)
                    .padding(1.5.dp)
                    .clip(CircleShape)
                    .background(p.accText),
            )
        }
    }
}

// ---------------- 文件和网址 ----------------

private fun actText(act: MentionAct): Int = when (act) {
    MentionAct.WRITE -> R.string.act_write
    MentionAct.EDIT -> R.string.act_edit
    MentionAct.MENTION -> R.string.act_mention
}

/** 顶栏「文件」：此会话写入、修改、提到的文件和网址（主机上确实在的，新的在前），底下是「浏览文件」。 */
@Composable
internal fun FilesSheet(nav: FileNav, session: String, onDismiss: () -> Unit) {
    val p = kuai
    val context = LocalContext.current
    var view by remember { mutableStateOf<MentionsView?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(session) {
        call { nav.core.sessionMentions(nav.host, session) }.fold({ view = it }, { error = it.reason() })
    }
    Sheet(onDismiss) {
        Column(Modifier.verticalScroll(rememberScrollState())) {
            Text(
                stringResource(R.string.files_and_links),
                color = p.fg,
                fontSize = 17.sp,
                fontWeight = FontWeight.SemiBold,
                modifier = Modifier.padding(start = 20.dp, end = 20.dp, top = 4.dp, bottom = 2.dp),
            )
            val now = view
            when {
                now == null && error == null -> Box(Modifier.fillMaxWidth().padding(vertical = 36.dp), contentAlignment = Alignment.Center) {
                    Spinner(20.dp)
                }
                now == null -> ErrorLine(error)
                now.files.isEmpty() && now.urls.isEmpty() -> Text(
                    stringResource(R.string.no_files),
                    color = p.dim,
                    fontSize = 14.5.sp,
                    textAlign = TextAlign.Center,
                    modifier = Modifier.fillMaxWidth().padding(vertical = 32.dp),
                )
                else -> {
                    if (now.files.isNotEmpty()) {
                        GroupLabel(stringResource(R.string.files_group))
                        Group {
                            now.files.forEachIndexed { i, row ->
                                if (i > 0) Divider()
                                val sub = listOf(row.place, stringResource(actText(row.act)), atText(row.at))
                                    .filter { it.isNotEmpty() }
                                    .joinToString(" · ")
                                FileLine({ FileTile(row.name, dir = false) }, row.name, sub) {
                                    onDismiss()
                                    nav.push(FilePage.View(row.file))
                                }
                            }
                        }
                    }
                    if (now.urls.isNotEmpty()) {
                        GroupLabel(stringResource(R.string.links_group))
                        Group {
                            now.urls.forEachIndexed { i, row ->
                                if (i > 0) Divider()
                                val sub = listOf(if (row.local) stringResource(R.string.local_url) else "", atText(row.at))
                                    .filter { it.isNotEmpty() }
                                    .joinToString(" · ")
                                FileLine(
                                    {
                                        Box(Modifier.size(36.dp, 34.dp).background(p.high, RoundedCornerShape(9.dp)), contentAlignment = Alignment.Center) {
                                            Ico(if (row.local) R.drawable.ic_monitor else R.drawable.ic_globe, p.mute, size = 18.dp)
                                        }
                                    },
                                    row.shown,
                                    sub,
                                    trailing = if (row.local) null else R.drawable.ic_external_link,
                                ) {
                                    onDismiss()
                                    if (row.local) nav.push(FilePage.Web(row.url)) else openUrl(context, row.url)
                                }
                            }
                        }
                    }
                }
            }
            Spacer(Modifier.height(12.dp))
            Group {
                MenuRow(R.drawable.ic_folder, stringResource(R.string.browse_files)) {
                    onDismiss()
                    nav.browse()
                }
            }
        }
    }
}

/** 出现的时刻（毫秒）写短；不知道（终端里的字没有时刻）是空的。 */
@Composable
private fun atText(at: ULong): String = if (at == 0uL) "" else whenText(at / 1000u)

@Composable
private fun GroupLabel(text: String) {
    Text(
        text,
        color = kuai.mute,
        fontSize = 13.sp,
        fontWeight = FontWeight.SemiBold,
        modifier = Modifier.padding(start = 20.dp, end = 20.dp, top = 12.dp, bottom = 6.dp),
    )
}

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
            is FilePage.Shot -> ShotScreen(nav, page)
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
    Column(Modifier.fillMaxSize().statusBarsPadding()) {
        TitleBar(baseName(page.shown).ifEmpty { nav.hostName }, if (page.shown.isEmpty()) null else nav.hostName, { nav.pop() })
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

// ---------------- 浏览文件 ----------------

private sealed class Listing {
    data object Busy : Listing()
    data class Failed(val reason: String) : Listing()
    data class Done(val rows: List<DirRow>) : Listing()
}

/**
 * 浏览读取范围：路径栏、目录在前；忽略的文件默认不列，⋮ 里打开后淡着列出。搜索按名称。返回：搜索中先
 * 退出搜索；点进来的回到上一处；从中间一层直接打开的往上一层，到顶再关掉。
 */
@Composable
private fun BrowseScreen(nav: FileNav, page: FilePage.Browse) {
    val p = kuai
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    var menu by remember { mutableStateOf(false) }
    var held by remember { mutableStateOf<Held?>(null) }
    var round by remember { mutableIntStateOf(0) }
    fun go(dir: String) {
        if (dir == page.dir) return
        page.history.add(page.dir)
        page.dir = dir
    }
    BackHandler {
        when {
            page.query != null -> page.query = null
            page.history.isNotEmpty() -> page.dir = page.history.removeAt(page.history.lastIndex)
            page.dir.isNotEmpty() -> page.dir = parentOf(page.dir)
            else -> nav.pop()
        }
    }
    Column(Modifier.fillMaxSize().statusBarsPadding()) {
        val query = page.query
        if (query != null) {
            SearchBar(query, onChange = { page.query = it }, onBack = { page.query = null }) {
                if (query.isEmpty()) page.query = null else page.query = ""
            }
            SearchResults(nav, page, query) { held = it }
        } else {
            TitleBar(page.name, nav.hostName, { nav.pop() }) {
                BarButton(R.drawable.ic_search, stringResource(R.string.search)) { page.query = "" }
                BarButton(R.drawable.ic_ellipsis_vertical, stringResource(R.string.more)) { menu = true }
            }
            Crumbs(page.name, page.dir) { go(it) }
            val dir = page.dir
            // 换一层时先转圈；同一层重试、刷新时留着原来的
            var listing by remember(dir) { mutableStateOf<Listing>(Listing.Busy) }
            LaunchedEffect(dir, round) {
                listing = call { nav.core.listDir(nav.host, page.root, dir) }.fold({ Listing.Done(it) }, { Listing.Failed(it.reason()) })
            }
            when (val now = listing) {
                is Listing.Busy -> Waiting(stringResource(R.string.reading))
                is Listing.Failed -> Empty(R.drawable.ic_triangle_alert, now.reason, action = stringResource(R.string.retry)) { round++ }
                is Listing.Done -> {
                    val rows = now.rows.filter { page.ignored || !it.ignored }
                    if (rows.isEmpty()) {
                        Text(
                            stringResource(R.string.no_files),
                            color = p.dim,
                            fontSize = 14.5.sp,
                            textAlign = TextAlign.Center,
                            modifier = Modifier.fillMaxWidth().padding(vertical = 48.dp),
                        )
                    } else {
                        LazyColumn(Modifier.fillMaxSize(), state = page.listOf(dir), contentPadding = PaddingValues(bottom = 16.dp)) {
                            items(rows, key = { it.name }) { row ->
                                val path = if (dir.isEmpty()) row.name else "$dir/${row.name}"
                                if (row !== rows.first()) Divider(64.dp)
                                val inside = row.dir || row.pack
                                DirLine(row, onLong = { held = Held(fileAt(page.root, path), row.dir, row.pack) }) {
                                    if (inside) go(path) else nav.push(FilePage.View(fileAt(page.root, path)))
                                }
                            }
                            item { Spacer(Modifier.navigationBarsPadding()) }
                        }
                    }
                }
            }
        }
    }
    held?.let { one -> FileSheet(nav, one.file, one.dir, one.pack, onOpen = {
        held = null
        if (one.dir || one.pack) {
            page.query = null
            go(one.file.path)
        } else {
            nav.push(FilePage.View(one.file))
        }
    }) { held = null } }
    if (menu) {
        Sheet({ menu = false }) {
            MenuRow(R.drawable.ic_eye, stringResource(R.string.show_ignored), checked = page.ignored) {
                page.ignored = !page.ignored
                menu = false
            }
            MenuRow(R.drawable.ic_copy, stringResource(R.string.copy_path)) {
                copyText(clipboard, scope, fileAt(page.root, page.dir).full)
                menu = false
            }
        }
    }
}

/** 长按着的一个文件、目录 */
private class Held(val file: FileRef, val dir: Boolean, val pack: Boolean)

/** 点了进到里面的，右边放个箭头 */
private fun intoIcon(into: Boolean): Int? = if (into) R.drawable.ic_chevron_right else null

@Composable
private fun DirLine(row: DirRow, onLong: () -> Unit, onClick: () -> Unit) {
    val sub = when {
        row.dir && row.count >= 0 -> pluralStringResource(R.plurals.items_count, row.count, row.count)
        row.dir -> if (row.mtime > 0u) whenText(row.mtime / 1000u) else ""
        else -> listOf(sizeText(row.size), if (row.mtime > 0u) whenText(row.mtime / 1000u) else "").filter { it.isNotEmpty() }.joinToString(" · ")
    }
    FileLine({ FileTile(row.name, row.dir) }, row.name, sub, dimmed = row.ignored, trailing = intoIcon(row.dir || row.pack), onLong = onLong, onClick = onClick)
}

/** 路径栏：范围的名字和各层，点了回到那一层；当前这层加粗。放不下时横着滑，停在最后。 */
@Composable
private fun Crumbs(rootName: String, dir: String, onGo: (String) -> Unit) {
    val p = kuai
    val parts = if (dir.isEmpty()) emptyList() else dir.split('/')
    val scroll = rememberScrollState()
    LaunchedEffect(dir) { scroll.scrollTo(scroll.maxValue) }
    Row(
        Modifier.fillMaxWidth().horizontalScroll(scroll).padding(start = 12.dp, end = 12.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        val segs = listOf(rootName to "") + parts.mapIndexed { i, name -> name to parts.take(i + 1).joinToString("/") }
        segs.forEachIndexed { i, (name, path) ->
            if (i > 0) Text("›", color = p.dim, fontSize = 14.sp, modifier = Modifier.padding(horizontal = 1.dp))
            val current = i == segs.lastIndex
            Text(
                name,
                color = if (current) p.fg else p.mute,
                fontSize = 14.sp,
                fontWeight = if (current) FontWeight.SemiBold else null,
                maxLines = 1,
                modifier = Modifier
                    .clip(RoundedCornerShape(8.dp))
                    .then(if (current) Modifier else Modifier.clickable { onGo(path) })
                    .padding(horizontal = 6.dp, vertical = 4.dp),
            )
        }
    }
}

/** 搜索时的顶栏：返回、输入框、清除（空着时点它退出搜索）。 */
@Composable
private fun SearchBar(query: String, onChange: (String) -> Unit, onBack: () -> Unit, onClear: () -> Unit) {
    val p = kuai
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    Row(
        Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(start = 4.dp, end = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        BarButton(R.drawable.ic_arrow_left, stringResource(R.string.back), onClick = onBack)
        Box(
            Modifier.weight(1f).height(42.dp).clip(RoundedCornerShape(21.dp)).background(p.surf).padding(horizontal = 16.dp),
            contentAlignment = Alignment.CenterStart,
        ) {
            if (query.isEmpty()) Text(stringResource(R.string.search_by_name), color = p.dim, fontSize = 16.sp)
            BasicTextField(
                query,
                onChange,
                singleLine = true,
                textStyle = TextStyle(color = p.fg, fontSize = 16.sp),
                cursorBrush = SolidColor(p.accText),
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search, autoCorrectEnabled = false),
                modifier = Modifier.fillMaxWidth().focusRequester(focus),
            )
        }
        BarButton(R.drawable.ic_x, stringResource(R.string.clear), onClick = onClear)
    }
}

@Composable
private fun SearchResults(nav: FileNav, page: FilePage.Browse, query: String, onHold: (Held) -> Unit) {
    val p = kuai
    var found by remember { mutableStateOf<List<FoundRow>?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(query, page.ignored) {
        if (query.isBlank()) {
            found = null
            return@LaunchedEffect
        }
        delay(250)
        call { nav.core.searchFiles(nav.host, page.root, query.trim(), page.ignored) }.fold(
            { found = it; error = null },
            { error = it.reason() },
        )
    }
    val rows = found
    when {
        query.isBlank() -> {}
        error != null -> ErrorLine(error)
        rows == null -> Box(Modifier.fillMaxWidth().padding(top = 48.dp), contentAlignment = Alignment.Center) { Spinner(20.dp) }
        rows.isEmpty() -> Text(
            stringResource(R.string.no_match_files),
            color = p.dim,
            fontSize = 14.5.sp,
            textAlign = TextAlign.Center,
            modifier = Modifier.fillMaxWidth().padding(vertical = 48.dp),
        )
        else -> LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(bottom = 16.dp)) {
            items(rows, key = { it.path }) { row ->
                if (row !== rows.first()) Divider(64.dp)
                val hold = { onHold(Held(fileAt(page.root, row.path), row.isDir, row.pack)) }
                FileLine({ FileTile(row.name, row.isDir) }, row.name, row.dir.ifEmpty { page.name }, trailing = intoIcon(row.isDir || row.pack), onLong = hold) {
                    if (row.isDir || row.pack) {
                        page.query = null
                        page.history.add(page.dir)
                        page.dir = row.path
                    } else {
                        nav.push(FilePage.View(fileAt(page.root, row.path)))
                    }
                }
            }
            item { Spacer(Modifier.navigationBarsPadding()) }
        }
    }
}
