package io.github.finmoor.kuai.ui

import android.annotation.SuppressLint
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Matrix
import android.media.ExifInterface
import android.net.Uri
import android.webkit.CookieManager
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.Image
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculatePan
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.MutableIntState
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChanged
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onPlaced
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.layout.positionInRoot
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.UriHandler
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.max
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.view.WindowCompat
import io.github.finmoor.kuai.Kuai
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.FileKind
import io.github.finmoor.kuai.core.FileRef
import io.github.finmoor.kuai.core.MdBlock
import io.github.finmoor.kuai.core.OpenKind
import io.github.finmoor.kuai.core.OpenedView
import io.github.finmoor.kuai.core.OutlineRow
import io.github.finmoor.kuai.core.PreviewView
import io.github.finmoor.kuai.core.SheetView
import io.github.finmoor.kuai.core.WebForward
import io.github.finmoor.kuai.core.fileAt
import io.github.finmoor.kuai.core.fileKind
import io.github.finmoor.kuai.core.fileLabel
import io.github.finmoor.kuai.core.imageUnsavable
import io.github.finmoor.kuai.core.isPdf
import io.github.finmoor.kuai.core.mimeOf
import io.github.finmoor.kuai.core.relJoin
import io.github.finmoor.kuai.core.rootLabel
import io.github.finmoor.kuai.core.sourceOutline
import io.github.finmoor.kuai.core.svgImage
import io.github.finmoor.kuai.front.ImageRef
import java.io.ByteArrayInputStream
import java.io.File
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.nio.ByteBuffer
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicReference
import kotlin.math.roundToInt
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** 网页里取主机上文件用的地址：拦下来经核心读（见 [PageView]）。`.invalid` 不会真的去解析。 */
private const val FILES_HOST = "files.kuai.invalid"

/** 图片、网页里的资源最多读这么大（同 fr-mobile 的 files.rs） */
/** SVG 画成它写的大小的几倍：和屏幕的密度差不多，显示出来大小正好；长的一边最多这么多像素 */
private const val SVG_ZOOM = 3f
private const val SVG_SIDE = 2000u

internal const val BLOB_MAX: ULong = 32uL * 1024uL * 1024uL

/** 不换行时一行最多显示这么多列；更长的默认换行。 */
private const val LINE_MAX = 2000

/** 「电脑」宽度按多宽排版 */
private const val DESKTOP_WIDTH = 1280

/** 查看页的 Markdown 里单独成段的图片怎么画（对话里不给，画成链接）。 */
internal val LocalMdImage = staticCompositionLocalOf<(@Composable (MdBlock) -> Unit)?> { null }

/** 读出来要显示的。 */
private sealed class Content {
    data object Busy : Content()
    data object Missing : Content()
    data class Failed(val reason: String) : Content()
    data class Dir(val file: FileRef) : Content()

    /** 网页：WebView 自己读，这里只记修改时间 */
    data class Page(val mtime: ULong) : Content()
    /** `note`：没给全时写什么（空的写「仅显示前 4 MB」） */
    class Lines(
        val lines: List<String>,
        val cols: Int,
        val size: ULong,
        val cut: Boolean,
        val mtime: ULong,
        val note: String = "",
        val outline: List<OutlineRow> = emptyList(),
    ) : Content()
    class Md(val blocks: List<MdBlock>, val mtime: ULong, val cut: String = "", val outline: List<OutlineRow> = emptyList()) : Content()

    /** 插件转出来的表格、网页 */
    class Sheets(val sheets: List<SheetView>, val cut: String, val mtime: ULong) : Content()
    class Html(val text: String, val mtime: ULong, val cut: String = "", val outline: List<OutlineRow> = emptyList()) : Content()
    class Pdf(val doc: PdfDoc, val mtime: ULong) : Content()

    /** `fixed`：转了方向也存不回去的原因；能存的是空的，null 是这里不提供（主机太旧、在压缩包里） */
    class Picture(val bitmap: Bitmap, val width: Int, val height: Int, val size: ULong, val mtime: ULong, val fixed: String? = null) : Content()

    /** 显示不了：二进制、太大、认不出的图片；`why` 是插件转不了的原因 */
    /** `retry`：再试一次可能就好了 */
    data class Other(val size: ULong, val mtime: ULong, val why: String = "", val retry: Boolean = why.isNotEmpty()) : Content()
}

private fun Content.outline(): List<OutlineRow> = when (this) {
    is Content.Lines -> outline
    is Content.Md -> outline
    is Content.Html -> outline
    else -> emptyList()
}

private fun Content.mtime(): ULong? = when (this) {
    is Content.Page -> mtime
    is Content.Lines -> mtime
    is Content.Md -> mtime
    is Content.Sheets -> mtime
    is Content.Html -> mtime
    is Content.Pdf -> mtime
    is Content.Picture -> mtime
    is Content.Other -> mtime
    else -> null
}

/** 怎么看：SVG 交给 WebView。 */
private fun viewKind(path: String): FileKind = if (isSvg(path)) FileKind.HTML else fileKind(path)

private fun isSvg(path: String) = path.lowercase().endsWith(".svg")

/** 文字切成行（制表符换成 4 个空格），顺带算最长一行占几列（中日韩字算两列）。 */
private fun linesOf(text: String): Pair<List<String>, Int> {
    val lines = text.split('\n').map { it.removeSuffix("\r").replace("\t", "    ") }
    var cols = 0
    for (line in lines) {
        var n = 0
        for (ch in line) n += if (ch.code >= 0x1100 && wide(ch.code)) 2 else 1
        if (n > cols) cols = n
    }
    return (if (lines.size > 1 && lines.last().isEmpty()) lines.dropLast(1) else lines) to cols
}

private fun wide(c: Int): Boolean =
    c in 0x1100..0x115F || c in 0x2E80..0xA4CF || c in 0xAC00..0xD7A3 || c in 0xF900..0xFAFF || c in 0xFE30..0xFE4F || c in 0xFF00..0xFF60 || c in 0xFFE0..0xFFE6

/** 解出图片，边长超过 `maxSide` 的按 2 的倍数缩小（原来的大小另外给出），照片照里面写的方向转正。认不出的是 null。SVG 系统
 * 不认，自己画（单独看的不来这里，见 [viewKind]）。 */
internal fun decodeImage(bytes: ByteArray, maxSide: Int = 3000): Triple<Bitmap, Int, Int>? {
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
    if (bounds.outWidth <= 0 || bounds.outHeight <= 0) {
        val drawn = svgImage(bytes, SVG_SIDE, SVG_ZOOM) ?: return null
        val (width, height) = drawn.width.toInt() to drawn.height.toInt()
        val bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
        bitmap.copyPixelsFromBuffer(ByteBuffer.wrap(drawn.pixels))
        return Triple(bitmap, width, height)
    }
    var sample = 1
    while (maxOf(bounds.outWidth, bounds.outHeight) / sample > maxSide) sample *= 2
    val bitmap = BitmapFactory.decodeByteArray(bytes, 0, bytes.size, BitmapFactory.Options().apply { inSampleSize = sample }) ?: return null
    val matrix = uprightOf(bytes) ?: return Triple(bitmap, bounds.outWidth, bounds.outHeight)
    val upright = Bitmap.createBitmap(bitmap, 0, 0, bitmap.width, bitmap.height, matrix, true)
    val sideways = (upright.width > upright.height) != (bitmap.width > bitmap.height)
    return if (sideways) Triple(upright, bounds.outHeight, bounds.outWidth) else Triple(upright, bounds.outWidth, bounds.outHeight)
}

/** 照片里写着的方向（EXIF）：要怎么转、翻才是正的；本来就正的是 null。 */
private fun uprightOf(bytes: ByteArray): Matrix? {
    val exif = runCatching { ExifInterface(ByteArrayInputStream(bytes)) }.getOrNull() ?: return null
    val matrix = Matrix()
    when (exif.getAttributeInt(ExifInterface.TAG_ORIENTATION, ExifInterface.ORIENTATION_NORMAL)) {
        ExifInterface.ORIENTATION_FLIP_HORIZONTAL -> matrix.postScale(-1f, 1f)
        ExifInterface.ORIENTATION_ROTATE_180 -> matrix.postRotate(180f)
        ExifInterface.ORIENTATION_FLIP_VERTICAL -> matrix.postScale(1f, -1f)
        ExifInterface.ORIENTATION_TRANSPOSE -> matrix.run { postRotate(90f); postScale(-1f, 1f) }
        ExifInterface.ORIENTATION_ROTATE_90 -> matrix.postRotate(90f)
        ExifInterface.ORIENTATION_TRANSVERSE -> matrix.run { postRotate(270f); postScale(-1f, 1f) }
        ExifInterface.ORIENTATION_ROTATE_270 -> matrix.postRotate(270f)
        else -> return null
    }
    return matrix
}

/**
 * 查看一个文件（只读）：网页、Markdown、图片、文字各有各的样子，显示不了的给出大小、可分享。每 3 秒看一次
 * 主机上的修改时间，改了在「刷新」上亮个点。
 */
@Composable
internal fun FileViewer(nav: FileNav, page: FilePage.View) {
    BackHandler { nav.pop() }
    val file = page.file
    val kind = remember(file.path) { viewKind(file.path) }
    var round by remember { mutableIntStateOf(0) }
    var content by remember { mutableStateOf<Content>(Content.Busy) }
    var changed by remember { mutableStateOf(false) }
    var menu by remember { mutableStateOf(false) }
    var bars by remember { mutableStateOf(true) }
    var info by remember { mutableStateOf<String?>(null) }
    val context = LocalContext.current
    val app = context.applicationContext as Kuai
    val places by app.board.places.collectAsState()
    val by = remember(file.path, places[nav.host]?.turn) { nav.core.openedBy(nav.host, file.path) }
    // 能当文字看、插件又能预览的有两面：上次看的哪面，没切过的照插件说的；Markdown 本来就先看排好的
    val sided = by.kind == OpenKind.PREVIEW && (kind == FileKind.TEXT || kind == FileKind.MARKDOWN)
    val preview = sided && (page.preview ?: app.side("file", by.extension) ?: (by.first || kind == FileKind.MARKDOWN))
    val source = if (sided) !preview else page.source && (kind == FileKind.HTML || kind == FileKind.MARKDOWN)
    val words = PdfWhy(stringResource(R.string.pdf_locked), stringResource(R.string.pdf_broken))
    LaunchedEffect(file, round, source, by.key) {
        // 看着的先留着，读好了再换
        if (content is Content.Failed || content is Content.Other || content is Content.Missing) content = Content.Busy
        content = load(nav, file, kind, source, by, context.cacheDir, words)
    }
    var outline by remember { mutableStateOf(false) }
    // 请内容跳到大纲里的一项：内容自己取走
    val jump = remember { mutableStateOf<OutlineRow?>(null) }
    val reach = remember { mutableIntStateOf(-1) }
    val now = content
    LaunchedEffect(now) {
        changed = false
        val stamp = now.mtime() ?: return@LaunchedEffect
        while (true) {
            delay(3000)
            val stat = call { nav.core.statFile(nav.host, file.root, file.path) }.getOrNull() ?: continue
            changed = !stat.exists || stat.mtime != stamp
        }
    }
    // 链接点到的是目录：换成浏览
    LaunchedEffect(now) {
        if (now is Content.Dir) {
            nav.pop()
            nav.push(FilePage.Browse(now.file.root, rootLabel(now.file.root), now.file.path))
        }
    }
    val name = baseName(file.path).ifEmpty { rootLabel(file.root) }
    val sub = nav.hostName + " · " + parentOf(file.path).ifEmpty { rootLabel(file.root) }
    val refreshable = now !is Content.Missing && now !is Content.Busy && (now !is Content.Other || now.retry)
    val header: @Composable () -> Unit = {
        TopBar(name, { nav.pop() }, sub = sub) {
            if (now.outline().isNotEmpty()) BarButton(R.drawable.ic_list_tree, stringResource(R.string.outline)) { outline = true }
            if (refreshable) {
                BarButton(R.drawable.ic_refresh_cw, stringResource(R.string.refresh), dot = changed) {
                    changed = false
                    round++
                }
            }
            BarButton(R.drawable.ic_ellipsis, stringResource(R.string.more)) { menu = true }
        }
    }
    // 预览和源文件的切换浮在底部；网页自己可能有底栏，不盖住它，收在「⋯」里
    val both = (sided || kind == FileKind.MARKDOWN || (kind == FileKind.HTML && isSvg(file.path))) && now !is Content.Missing && now !is Content.Dir
    val body: @Composable (PaddingValues) -> Unit = { pad ->
        when (now) {
            is Content.Busy, is Content.Dir -> Below(pad) { Waiting(stringResource(R.string.reading)) }
            is Content.Missing -> Below(pad) { MissingBody(file.full) }
            is Content.Failed -> Below(pad) { Empty(R.drawable.ic_triangle_alert, stringResource(R.string.file_failed), now.reason, action = stringResource(R.string.retry)) { round++ } }
            is Content.Other -> Below(pad) { OtherBody(nav, file, now, if (now.retry) ({ round++ }) else null) }
            is Content.Page -> Below(pad) { FilePageView(nav, file, page.width, round) { info = it } }
            is Content.Md -> MarkdownDoc(nav, file, now, page.scroll, pad, jump, reach) { CutBand(now.cut) }
            is Content.Sheets -> SheetsView(now.sheets, now.cut, pad)
            is Content.Html -> Below(pad) {
                CutBand(now.cut)
                HtmlView(now.text, jump)
            }
            is Content.Pdf -> PdfBody(now.doc, page.list, pad)
            is Content.Lines -> {
                LaunchedEffect(now, jump.value) {
                    val to = jump.value ?: return@LaunchedEffect
                    jump.value = null
                    // 头一项是上面的说明；让开顶栏
                    page.list.scrollToItem(to.block.toInt() + 1)
                }
                val count = pluralStringResource(R.plurals.lines_count, now.lines.size, now.lines.size)
                CodeLines(
                    now.lines,
                    wrap = page.wrap ?: (now.cols > LINE_MAX),
                    state = page.list,
                    cols = now.cols,
                    pad = pad,
                    end = if (now.cut) "" else "$count · ${sizeText(now.size)}",
                ) { if (now.cut) CutBand(now.note.ifEmpty { stringResource(R.string.file_cut, sizeText(now.size)) }) }
            }
            is Content.Picture -> {}
        }
    }
    when {
        now is Content.Picture -> PictureBody(now, bars, header, { bars = !bars }) { turns ->
            val done = call { nav.core.rotateImage(nav.host, file.root, file.path, turns.toUByte(), now.size, now.mtime) }
            // 存成了、别处改过了都重新读
            if (done.isSuccess) round++
            done.map { it.conflict }
        }
        // 网页铺到底，顶栏不盖在它上面
        !both && (now is Content.Page || now is Content.Html) -> Column(Modifier.fillMaxSize().statusBarsPadding()) {
            header()
            body(PaddingValues(0.dp))
        }
        else -> Page(
            head = header,
            foot = if (!both) null else ({
                FootMiddle {
                    Segments(listOf(stringResource(R.string.preview), stringResource(R.string.source_file)), if (source) 1 else 0, glass = true) {
                        if (sided) {
                            page.preview = it == 0
                            app.setSide("file", by.extension, it == 0)
                        } else {
                            page.source = it == 1
                        }
                    }
                }
            }),
            content = body,
        )
    }
    if (outline) {
        val rows = now.outline()
        if (rows.isEmpty()) {
            outline = false
        } else {
            val at = if (now is Content.Lines) rows.indexOfLast { it.block.toInt() <= page.list.firstVisibleItemIndex } else reach.intValue
            OutlineSheet(rows, at, { outline = false }) {
                reach.intValue = rows.indexOf(it)
                jump.value = it
            }
        }
    }
    if (menu) ViewerMenu(nav, page, kind, now, info, by) { menu = false }
}

/** 图片铺满黑底，顶栏和下面的尺寸点一下收起；状态栏用浅色字。左右转只是这么看，存回文件要点「保存」：`onSave` 拿到顺时针几个
 * 90°，回的是文件是不是在别处改过了（没存）。 */
@Composable
private fun PictureBody(
    picture: Content.Picture,
    bars: Boolean,
    header: @Composable () -> Unit,
    onTap: () -> Unit,
    onSave: suspend (Int) -> Result<Boolean>,
) {
    LightStatusIcons()
    val scope = rememberCoroutineScope()
    var turns by remember(picture) { mutableIntStateOf(0) }
    var saving by remember(picture) { mutableStateOf(false) }
    // 换成重新读的那一份以后还要看得到
    var said by remember { mutableStateOf("") }
    val moved = stringResource(R.string.rotate_conflict)
    val shown = remember(picture, turns) { turned(picture.bitmap, turns).asImageBitmap() }
    CompositionLocalProvider(LocalPalette provides DarkPalette) {
        Box(Modifier.fillMaxSize().background(Color.Black)) {
            ImageBody(shown, {}, onTap)
            if (bars) {
                Box(Modifier.fillMaxWidth().background(Color.Black.copy(alpha = 0.6f)).statusBarsPadding()) { header() }
                Column(Modifier.align(Alignment.BottomCenter), horizontalAlignment = Alignment.CenterHorizontally) {
                    ViewTools(Modifier.padding(bottom = 14.dp), {
                        turns = (turns + it) % 4
                        said = ""
                    }, trail = {
                        if (turns != 0 && picture.fixed == "") {
                            Btn(stringResource(R.string.save), Modifier.padding(start = 6.dp, end = 4.dp), Kind.MAIN, busy = saving) {
                                if (saving) return@Btn
                                saving = true
                                scope.launch {
                                    onSave(turns).fold({ if (it) said = moved }, {
                                        said = it.reason()
                                        saving = false
                                    })
                                }
                            }
                        }
                    })
                    val why = if (turns != 0) picture.fixed.orEmpty() else ""
                    PictureNote(listOf(picture.note(turns), why, said).filter { it.isNotEmpty() }.joinToString(" · "), Modifier)
                }
            }
        }
    }
}

private fun Content.Picture.note(turns: Int = 0) = (if (turns % 2 == 0) "$width × $height" else "$height × $width") + " · ${sizeText(size)}"

/** 看图时最下面一条：尺寸、大小。 */
@Composable
private fun PictureNote(text: String, modifier: Modifier) {
    Text(
        text,
        color = kuai.fg,
        fontSize = 13.sp,
        modifier = modifier
            .fillMaxWidth()
            .background(Color.Black.copy(alpha = 0.6f))
            .navigationBarsPadding()
            .padding(horizontal = 18.dp, vertical = 12.dp),
    )
}

/** 看几张图（对话里的、插件的配图）：左右滑动换一张，放大了的先复原再换。`sub`：只有一张时名字下面写的。 */
@Composable
internal fun ShotScreen(page: FilePage.Shot, sub: String, onBack: () -> Unit) {
    BackHandler(onBack = onBack)
    var bars by remember(page) { mutableStateOf(true) }
    var zoomed by remember(page) { mutableStateOf(false) }
    val sizes = remember(page) { mutableStateMapOf<Int, String>() }
    val turns = remember(page) { mutableStateMapOf<Int, Int>() }
    val pager = rememberPagerState(page.start) { page.images.size }
    val at = pager.currentPage
    LightStatusIcons()
    CompositionLocalProvider(LocalPalette provides DarkPalette) {
        Box(Modifier.fillMaxSize().background(Color.Black)) {
            HorizontalPager(
                pager,
                Modifier.fillMaxSize(),
                beyondViewportPageCount = 1,
                pageSpacing = 12.dp,
                userScrollEnabled = !zoomed,
            ) { nth ->
                ShotBody(page.shots, page.images[nth], turns[nth] ?: 0, { sizes[nth] = it }, { if (nth == pager.currentPage) zoomed = it }) { bars = !bars }
            }
            if (bars) {
                Box(Modifier.fillMaxWidth().background(Color.Black.copy(alpha = 0.6f)).statusBarsPadding()) {
                    val name = page.images[at].name.ifEmpty { stringResource(R.string.image) }
                    TopBar(name, onBack, sub = if (page.images.size > 1) "${at + 1} / ${page.images.size}" else sub) {}
                }
                Column(Modifier.align(Alignment.BottomCenter), horizontalAlignment = Alignment.CenterHorizontally) {
                    ViewTools(Modifier.padding(bottom = 14.dp), { turns[at] = ((turns[at] ?: 0) + it) % 4 })
                    PictureNote(sizes[at].orEmpty(), Modifier)
                }
            }
        }
    }
}

/** 其中一张：没取到以前先放大缩略图。 */
@Composable
private fun ShotBody(shots: Shots, image: ImageRef, turns: Int, onSize: (String) -> Unit, onZoom: (Boolean) -> Unit, onTap: () -> Unit) {
    var round by remember { mutableIntStateOf(0) }
    var content by remember { mutableStateOf<Content>(Content.Busy) }
    val unshown = stringResource(R.string.image_failed)
    LaunchedEffect(round, shots.turn) {
        if (content is Content.Picture) return@LaunchedEffect
        content = Content.Busy
        content = shots.read(image.id).fold({ bytes ->
            when (val got = call { decodeImage(bytes) }.getOrNull()) {
                null -> Content.Failed(unshown)
                else -> Content.Picture(got.first, got.second, got.third, bytes.size.toULong(), 0u)
            }
        }, { Content.Failed(it.reason()) })
        (content as? Content.Picture)?.let { onSize(it.note()) }
    }
    when (val now = content) {
        is Content.Picture -> ImageBody(remember(now, turns) { turned(now.bitmap, turns).asImageBitmap() }, onZoom, onTap)
        is Content.Failed -> Empty(R.drawable.ic_triangle_alert, unshown, now.reason.takeIf { it != unshown }.orEmpty(), action = stringResource(R.string.retry)) { round++ }
        else -> Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
            shots.kept(image.id)?.let { Image(it, contentDescription = null, contentScale = ContentScale.Fit, modifier = Modifier.fillMaxSize()) }
            Sticks(34.dp)
        }
    }
}

/** 打不开的 PDF 写什么：加了密的，坏了的。 */
private class PdfWhy(val locked: String, val broken: String)

private suspend fun load(nav: FileNav, file: FileRef, kind: FileKind, source: Boolean, by: OpenedView, cache: File, words: PdfWhy): Content {
    val core = nav.core
    // 不能直接显示的：主机上有插件能转就转出来
    suspend fun preview(size: ULong, mtime: ULong): Content = call {
        when (val got = core.readPreview(nav.host, file.root, file.path, rich = true)) {
            is PreviewView.None -> Content.Other(size, mtime)
            is PreviewView.Refused -> Content.Other(size, mtime, got.why)
            is PreviewView.Markdown -> Content.Md(got.blocks, mtime, got.cut, got.outline)
            is PreviewView.Text -> {
                val (lines, cols) = linesOf(got.text)
                Content.Lines(lines, cols, size, got.cut.isNotEmpty(), mtime, got.cut)
            }
            is PreviewView.Html -> Content.Html(got.text, mtime, got.cut, got.outline)
            is PreviewView.Sheets -> Content.Sheets(got.sheets, got.cut, mtime)
        }
    }.getOrElse { Content.Failed(it.reason()) }
    val stat = call { core.statFile(nav.host, file.root, file.path) }.getOrElse { return Content.Failed(it.reason()) }
    if (!stat.exists) return Content.Missing
    if (stat.dir || by.kind == OpenKind.FOLDER) return Content.Dir(file)
    if (isPdf(file.path)) {
        return call {
            val dest = File.createTempFile("view", ".pdf", File(cache, "pdf").apply { mkdirs() })
            runCatching {
                core.saveFile(nav.host, file.root, file.path, dest.path)
                PdfDoc(dest)
            }.onFailure { dest.delete() }.getOrThrow()
        }.fold({ Content.Pdf(it, stat.mtime) }, {
            // 加了密的、坏了的系统打不开；没读到的照样报
            when (it) {
                is SecurityException -> Content.Other(stat.size, stat.mtime, words.locked, retry = false)
                is IOException -> Content.Other(stat.size, stat.mtime, words.broken, retry = false)
                else -> Content.Failed(it.reason())
            }
        })
    }
    if (!source && by.kind == OpenKind.PREVIEW && (kind == FileKind.TEXT || kind == FileKind.MARKDOWN)) {
        val shown = preview(stat.size, stat.mtime)
        // 刚停用了、认不出来的照原来的看
        if (shown !is Content.Other || shown.why.isNotEmpty()) return shown
    }
    if (source || kind == FileKind.TEXT) {
        val shown = call {
            val text = core.readText(nav.host, file.root, file.path)
            if (text.binary) {
                null
            } else {
                val (lines, cols) = linesOf(text.text)
                Content.Lines(lines, cols, text.size, text.cut, text.mtime, outline = if (kind == FileKind.MARKDOWN) sourceOutline(text.text) else emptyList())
            }
        }.getOrElse { return Content.Failed(it.reason()) }
        return shown ?: preview(stat.size, stat.mtime)
    }
    return when (kind) {
        FileKind.HTML -> Content.Page(stat.mtime)
        FileKind.MARKDOWN -> call {
            val md = core.readMarkdown(nav.host, file.root, file.path)
            Content.Md(md.blocks, md.text.mtime, outline = md.outline)
        }.getOrElse { Content.Failed(it.reason()) }
        FileKind.IMAGE -> call {
            val blob = core.readBlob(nav.host, file.root, file.path, BLOB_MAX)
            val image = if (blob.tooBig) null else decodeImage(blob.bytes)
            if (image == null) {
                Content.Other(blob.size, blob.mtime)
            } else {
                val fixed = if (core.canRotate(nav.host, file)) imageUnsavable(blob.bytes) else null
                Content.Picture(image.first, image.second, image.third, blob.size, blob.mtime, fixed)
            }
        }.getOrElse { Content.Failed(it.reason()) }
        else -> preview(stat.size, stat.mtime)
    }
}

/** 显示着时状态栏用浅色的字和图标（黑底上看得清），离开时还原。 */
@Composable
private fun LightStatusIcons() {
    val view = LocalView.current
    DisposableEffect(view) {
        val window = view.context.activity()?.window ?: return@DisposableEffect onDispose {}
        val bars = WindowCompat.getInsetsController(window, view)
        val was = bars.isAppearanceLightStatusBars
        bars.isAppearanceLightStatusBars = false
        onDispose { bars.isAppearanceLightStatusBars = was }
    }
}

/** 未找到：可能已被删除或移动，可复制路径。 */
@Composable
private fun MissingBody(full: String) {
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    Empty(
        R.drawable.ic_file_x,
        stringResource(R.string.file_missing),
        stringResource(R.string.file_missing_body),
        action = stringResource(R.string.copy_path),
    ) { copyText(clipboard, scope, full) }
}

/** 显示不了的文件：类型、大小、修改时间，可分享、复制路径。 */
@Composable
private fun OtherBody(nav: FileNav, file: FileRef, other: Content.Other, onRetry: (() -> Unit)?) {
    val p = kuai
    val context = LocalContext.current
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    var sharing by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val label = remember(file.path) { fileLabel(file.path) }
    val meta = listOf(label, sizeText(other.size), if (other.mtime > 0u) whenText(other.mtime / 1000u) else "")
        .filter { it.isNotEmpty() }
        .joinToString(" · ")
    Column(
        Modifier.fillMaxWidth().padding(horizontal = 36.dp, vertical = 64.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        EmptyMark(R.drawable.ic_file)
        Spacer(Modifier.height(16.dp))
        Text(other.why.ifEmpty { stringResource(R.string.file_unpreviewable) }, color = p.fg, fontSize = 19.sp, lineHeight = 28.sp, fontWeight = FontWeight.SemiBold, textAlign = TextAlign.Center)
        Spacer(Modifier.height(4.dp))
        Text(meta, color = p.mute, fontSize = 14.5.sp, textAlign = TextAlign.Center)
        Spacer(Modifier.height(20.dp))
        Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Box(Modifier.weight(1f)) {
                Btn(stringResource(R.string.share), kind = Kind.SOFT, wide = true, busy = sharing, icon = R.drawable.ic_share_2) {
                    if (sharing) return@Btn
                    sharing = true
                    scope.launch {
                        shareFile(context, nav.core, nav.host, file).onFailure { error = it.reason() }
                        sharing = false
                    }
                }
            }
            Box(Modifier.weight(1f)) {
                Btn(stringResource(R.string.copy_path), kind = Kind.SOFT, wide = true, icon = R.drawable.ic_copy) { copyText(clipboard, scope, file.full) }
            }
        }
        if (onRetry != null) {
            Spacer(Modifier.height(10.dp))
            Btn(stringResource(R.string.retry), kind = Kind.SOFT, wide = true, icon = R.drawable.ic_refresh_cw, onClick = onRetry)
        }
        ErrorLine(error)
    }
}

/** 查看页的「⋯」：网页的宽度和源码，自动换行、分享、复制路径，插件的命令。 */
@Composable
private fun ViewerMenu(nav: FileNav, page: FilePage.View, kind: FileKind, content: Content, info: String?, by: OpenedView, onDismiss: () -> Unit) {
    val context = LocalContext.current
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    var sharing by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    var opening by remember { mutableStateOf(false) }
    if (opening) return OpenerSheet(nav, by, onDismiss)
    Sheet(onDismiss, baseName(page.file.path)) {
        PathLine(parentOf(page.file.path))
        if (kind == FileKind.HTML && !page.source && content is Content.Page && !isSvg(page.file.path)) {
            WidthRow(page.width, info) { page.width = it }
        }
        if (kind == FileKind.HTML && !isSvg(page.file.path)) {
            MenuRow(
                if (page.source) R.drawable.ic_monitor else R.drawable.ic_code,
                stringResource(if (page.source) R.string.view_page else R.string.view_source),
            ) {
                page.source = !page.source
                onDismiss()
            }
        }
        if (by.choices.size > 1) OpenerRow(by) { opening = true }
        if (content is Content.Lines) {
            val wrap = page.wrap ?: (content.cols > LINE_MAX)
            SwitchRow(stringResource(R.string.wrap_lines), wrap) { page.wrap = it }
        }
        if (content !is Content.Missing) {
            MenuRow(R.drawable.ic_share_2, stringResource(if (sharing) R.string.sharing else R.string.share), busy = sharing) {
                if (sharing) return@MenuRow
                sharing = true
                scope.launch {
                    shareFile(context, nav.core, nav.host, page.file).fold({ onDismiss() }, { error = it.reason() })
                    sharing = false
                }
            }
        }
        MenuRow(R.drawable.ic_copy, stringResource(R.string.copy_path)) {
            copyText(clipboard, scope, page.file.full)
            onDismiss()
        }
        if (content !is Content.Missing) FileCommands(nav, page.file, onDismiss)
        ErrorLine(error)
    }
}

/** 「页面宽度」：自动、手机、电脑三段，下面一行写现在怎么排的。 */
@Composable
private fun WidthRow(width: PageWidth, info: String?, onPick: (PageWidth) -> Unit) {
    val p = kuai
    Column(Modifier.fillMaxWidth().padding(start = EDGE, end = EDGE, top = 4.dp, bottom = 10.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(14.dp)) {
            Box(Modifier.widthIn(min = 22.dp), contentAlignment = Alignment.Center) { Ico(R.drawable.ic_monitor, p.mute, size = 20.dp) }
            Column(Modifier.weight(1f)) {
                Text(stringResource(R.string.page_width), color = p.fg)
                if (!info.isNullOrEmpty()) Text(info, color = p.mute, fontSize = 13.5.sp, lineHeight = 19.sp)
            }
        }
        Segments(
            listOf(stringResource(R.string.width_auto), stringResource(R.string.width_phone), stringResource(R.string.width_desktop)),
            width.ordinal,
            Modifier.padding(top = 10.dp).fillMaxWidth(),
        ) { onPick(PageWidth.entries[it]) }
    }
}

/** 没给全的说明（顶上一条）；空的不画。 */
@Composable
internal fun CutBand(text: String) {
    if (text.isNotEmpty()) SumLine { Sum(text) }
}

/** 插件转出来的网页在 WebView 里的地址：`.invalid` 不会真的去解析，只认这一个。 */
private const val HTML_PAGE = "https://page.kuai.invalid/"

/** 插件转出来的网页：不跑脚本、不联网，除了它自己什么也读不到。`jump`：跳到大纲里的一项。 */
@Composable
internal fun HtmlView(text: String, jump: MutableState<OutlineRow?>? = null) {
    val context = LocalContext.current
    val page = remember { AtomicReference(ByteArray(0)) }
    val web = remember {
        WebView(context).apply {
            settings.javaScriptEnabled = false
            settings.allowFileAccess = false
            settings.allowContentAccess = false
            settings.builtInZoomControls = true
            settings.displayZoomControls = false
            webViewClient = object : WebViewClient() {
                override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
                    openUrl(context, request.url.toString())
                    return true
                }

                override fun shouldInterceptRequest(view: WebView, request: WebResourceRequest): WebResourceResponse {
                    val own = request.isForMainFrame && request.url.toString().substringBefore('#') == HTML_PAGE
                    val (code, why) = if (own) 200 to "OK" else 403 to "Forbidden"
                    return WebResourceResponse("text/html", "utf-8", code, why, emptyMap(), ByteArrayInputStream(if (own) page.get() else ByteArray(0)))
                }
            }
        }
    }
    DisposableEffect(web) { onDispose { web.destroy() } }
    LaunchedEffect(text) {
        page.set(text.toByteArray())
        web.loadUrl(HTML_PAGE)
    }
    LaunchedEffect(jump?.value) {
        val to = jump?.value ?: return@LaunchedEffect
        jump.value = null
        web.loadUrl("$HTML_PAGE#${to.id}")
    }
    AndroidView({ web }, Modifier.fillMaxSize().clipToBounds())
}

// ---------------- 文字 ----------------

/** 一段文字带行号，长行折行。`top` 是它上面的几行。 */
@Composable
internal fun PlainLines(text: String, pad: PaddingValues, top: @Composable () -> Unit) {
    val (lines, cols) = remember(text) { linesOf(text) }
    CodeLines(lines, wrap = true, state = rememberLazyListState(), cols = cols, pad = pad, top = top)
}

/** 等宽的文字带行号。不换行时整块横着滑（宽度照最长的一行，最多 [LINE_MAX] 列），`top` 留在原处；`end` 写在最后。 */
@Composable
private fun CodeLines(
    lines: List<String>,
    wrap: Boolean,
    state: LazyListState,
    cols: Int,
    pad: PaddingValues,
    end: String = "",
    top: @Composable () -> Unit = {},
) {
    val p = kuai
    val density = LocalDensity.current
    val measurer = rememberTextMeasurer()
    val style = LocalTextStyle.current.copy(fontFamily = FontFamily.Monospace, fontSize = 12.5.sp, lineHeight = 21.sp)
    val charW = remember(density) { measurer.measure("0000000000", style).size.width / 10f }
    val digits = lines.size.toString().length
    val gutter = with(density) { (charW * digits).toDp() } + 28.dp
    val row: @Composable (Int) -> Unit = { i ->
        Row(Modifier.fillMaxWidth().padding(end = 18.dp)) {
            Text(
                (i + 1).toString(),
                color = p.dim,
                style = style.copy(fontSize = 12.sp),
                textAlign = TextAlign.End,
                modifier = Modifier.alignByBaseline().width(gutter).padding(end = 14.dp),
            )
            val line = lines[i]
            Text(
                if (!wrap && line.length > LINE_MAX) line.take(LINE_MAX) + "…" else line,
                color = p.fg,
                style = style,
                softWrap = wrap,
                maxLines = if (wrap) Int.MAX_VALUE else 1,
                modifier = if (wrap) Modifier.alignByBaseline().weight(1f) else Modifier.alignByBaseline(),
            )
        }
    }
    val said: @Composable () -> Unit = { if (end.isNotEmpty()) SumLine(Modifier.padding(top = 8.dp)) { Sum(end) } }
    if (wrap) {
        LazyColumn(Modifier.fillMaxSize(), state = state, contentPadding = pad) {
            item { top() }
            items(lines.size) { row(it) }
            item { said() }
        }
        return
    }
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val room = maxWidth
        val width = max(with(density) { (charW * cols.coerceAtMost(LINE_MAX + 1)).toDp() } + gutter + 30.dp, room)
        val across = rememberScrollState()
        // 横着滑时留在原处
        val still: @Composable (@Composable () -> Unit) -> Unit = { Box(Modifier.offset { IntOffset(across.value, 0) }.width(room)) { it() } }
        Box(Modifier.fillMaxSize().horizontalScroll(across)) {
            LazyColumn(Modifier.width(width).fillMaxHeight(), state = state, contentPadding = pad) {
                item { still(top) }
                items(lines.size) { row(it) }
                item { still(said) }
            }
        }
    }
}

// ---------------- Markdown ----------------

/** Markdown 排好显示；里面的相对链接、图片按这个文件所在的目录找，网址照对话里的规则开。 */
@Composable
private fun MarkdownDoc(
    nav: FileNav,
    file: FileRef,
    md: Content.Md,
    scroll: ScrollState,
    pad: PaddingValues,
    jump: MutableState<OutlineRow?>,
    reach: MutableIntState,
    top: @Composable () -> Unit,
) {
    val dir = parentOf(file.path)
    val handler = remember(file) {
        object : UriHandler {
            override fun openUri(uri: String) {
                when {
                    uri.startsWith("#") -> {}
                    uri.contains("://") || uri.startsWith("mailto:") -> nav.openLink(uri)
                    else -> when (val rel = relJoin(dir, uri)) {
                        null -> nav.openText(uri)
                        else -> if (uri.substringBefore('#').substringBefore('?').endsWith("/")) {
                            nav.push(FilePage.Browse(file.root, rootLabel(file.root), rel.trimEnd('/')))
                        } else {
                            nav.push(FilePage.View(fileAt(file.root, rel)))
                        }
                    }
                }
            }
        }
    }
    val image: @Composable (MdBlock) -> Unit = { MdImage(nav, file, dir, it) }
    CompositionLocalProvider(LocalUriHandler provides handler, LocalLinkHold provides null, LocalMdImage provides image) {
        // 各标题（第几块）排在内容的哪里
        val heads = remember(md) { HashMap<Int, Float>() }
        val room = remember { floatArrayOf(0f) }
        val under = with(LocalDensity.current) { pad.calculateTopPadding().toPx() }
        LaunchedEffect(md, jump.value) {
            val to = jump.value ?: return@LaunchedEffect
            jump.value = null
            heads[to.block.toInt()]?.let { scroll.animateScrollTo((it - under).roundToInt()) }
        }
        LaunchedEffect(md) {
            snapshotFlow { scroll.value }.collect { gone ->
                reach.intValue = reached(md.outline.map { heads[it.block.toInt()] }, gone + under + 24)
            }
        }
        BoxWithConstraints(Modifier.fillMaxSize().onPlaced { room[0] = it.positionInRoot().y }) {
            Column(Modifier.fillMaxSize().verticalScroll(scroll).padding(pad.wideIn(maxWidth))) {
                top()
                Column(Modifier.padding(horizontal = EDGE)) {
                    Markdown(md.blocks, onHead = { at, place -> heads[at] = place.positionInRoot().y - room[0] + scroll.value })
                }
            }
        }
    }
}

/** Markdown 里单独成段的图片：读主机上的文件画出来，点了单独查看；读不到的写成链接。 */
@Composable
private fun MdImage(nav: FileNav, file: FileRef, dir: String, block: MdBlock) {
    val p = kuai
    val rel = remember(block.code) { relJoin(dir, block.code) }
    var image by remember(rel) { mutableStateOf<ImageBitmap?>(null) }
    var failed by remember(rel) { mutableStateOf(rel == null) }
    LaunchedEffect(rel) {
        if (rel == null) return@LaunchedEffect
        call {
            val blob = nav.core.readBlob(nav.host, file.root, rel, BLOB_MAX)
            if (blob.tooBig) null else decodeImage(blob.bytes, 2000)?.first?.asImageBitmap()
        }.fold({ if (it == null) failed = true else image = it }, { failed = true })
    }
    val shown = image
    when {
        shown != null -> {
            val density = LocalDensity.current
            val natural = with(density) { shown.width.toDp() }
            Image(
                shown,
                contentDescription = block.spans.joinToString("") { it.text },
                contentScale = ContentScale.FillWidth,
                modifier = Modifier
                    .widthIn(max = natural)
                    .fillMaxWidth()
                    .aspectRatio(shown.width.toFloat() / shown.height)
                    .clip(RoundedCornerShape(10.dp))
                    .clickable { if (rel != null) nav.push(FilePage.View(fileAt(file.root, rel))) },
            )
        }
        failed -> ImageLink(block)
        else -> Box(Modifier.fillMaxWidth().height(120.dp).background(p.hov, RoundedCornerShape(10.dp)), contentAlignment = Alignment.Center) {
            Sticks(20.dp)
        }
    }
}

/** 图片画成一行链接：图标和说明文字（没有就写文件名），点了打开。 */
@Composable
internal fun ImageLink(block: MdBlock) {
    val p = kuai
    val uri = LocalUriHandler.current
    val alt = block.spans.joinToString("") { it.text }.ifEmpty { baseName(block.code) }
    Row(
        Modifier.clip(RoundedCornerShape(8.dp)).clickable { uri.openUri(block.code) }.padding(vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Ico(R.drawable.ic_image, p.mute, size = 18.dp)
        Text(alt, color = p.act, fontSize = 16.sp, textDecoration = TextDecoration.Underline, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

// ---------------- 图片 ----------------

/** 图片：双指缩放、拖动，双击放大或复原，单击 `onTap`。没放大时单指的滑动留给外面（换一张）。 */
@Composable
private fun ImageBody(bitmap: ImageBitmap, onZoom: (Boolean) -> Unit, onTap: () -> Unit) {
    var scale by remember(bitmap) { mutableFloatStateOf(1f) }
    var offset by remember(bitmap) { mutableStateOf(Offset.Zero) }
    var box by remember { mutableStateOf(IntSize.Zero) }
    val tap by rememberUpdatedState(onTap)
    val zoomed = scale > 1.01f
    LaunchedEffect(zoomed) { onZoom(zoomed) }
    // 滑到别的图了又没扔掉的、扔掉的：都不再占着
    DisposableEffect(Unit) { onDispose { onZoom(false) } }
    fun clamp(o: Offset): Offset {
        val maxX = box.width * (scale - 1) / 2
        val maxY = box.height * (scale - 1) / 2
        return Offset(o.x.coerceIn(-maxX, maxX), o.y.coerceIn(-maxY, maxY))
    }
    Box(
        Modifier
            .fillMaxSize()
            .onSizeChanged { box = it }
            .pointerInput(bitmap) {
                detectTapGestures(
                    onTap = { tap() },
                    onDoubleTap = { at ->
                        if (scale > 1.01f) {
                            scale = 1f
                            offset = Offset.Zero
                        } else {
                            scale = 2.5f
                            // 点哪放大哪
                            val center = Offset(box.width / 2f, box.height / 2f)
                            offset = clamp((center - at) * (scale - 1))
                        }
                    },
                )
            }
            .pointerInput(bitmap) {
                val slop = viewConfiguration.touchSlop
                awaitEachGesture {
                    awaitFirstDown(requireUnconsumed = false)
                    var gone = Offset.Zero
                    var moving = false
                    do {
                        val event = awaitPointerEvent()
                        val fingers = event.changes.count { it.pressed }
                        if (event.changes.any { it.isConsumed }) break
                        if (fingers >= 2 || scale > 1.01f) {
                            val (pan, zoom) = event.calculatePan() to event.calculateZoom()
                            gone += pan
                            moving = moving || fingers >= 2 || gone.getDistance() > slop
                            if (moving) {
                                scale = (scale * zoom).coerceIn(1f, 8f)
                                offset = if (scale <= 1f) Offset.Zero else clamp(offset + pan)
                                event.changes.forEach { if (it.positionChanged()) it.consume() }
                            }
                        }
                    } while (event.changes.any { it.pressed })
                }
            },
    ) {
        Image(
            bitmap,
            contentDescription = null,
            contentScale = ContentScale.Fit,
            modifier = Modifier.fillMaxSize().graphicsLayer {
                scaleX = scale
                scaleY = scale
                translationX = offset.x
                translationY = offset.y
            },
        )
    }
}

// ---------------- 网页 ----------------

/**
 * 量网页：内容宽、排版宽（CSS 像素）。排版宽量的是初始包含块（没写 viewport 的页面 WebView 按 980 排，
 * `clientWidth` 却报成内容宽），用一个铺满它的绝对定位块。
 */
private const val MEASURE = """(function(){var d=document.documentElement,e=document.createElement('div');
e.style.cssText='position:absolute;left:0;top:0;width:100%;height:0;visibility:hidden';d.appendChild(e);
var w=Math.round(e.getBoundingClientRect().width);e.remove();return [d.scrollWidth,w]})()"""

/** 网页量出来的宽度（CSS 像素）：内容、排版、屏幕。 */
private class Measured(val content: Int, val layout: Int, val screen: Int)

@Composable
private fun widthInfo(width: PageWidth, m: Measured): String {
    val fit = maxOf(m.content, m.layout)
    val pct = { total: Int -> if (total <= 0) 100 else (m.screen * 100 + total / 2) / total }
    return when (width) {
        PageWidth.AUTO ->
            if (fit > m.screen + 1) stringResource(R.string.width_info_fit, fit, pct(fit)) else stringResource(R.string.width_info_plain, m.content)
        PageWidth.PHONE ->
            stringResource(if (m.content > m.screen + 1) R.string.width_info_phone_wide else R.string.width_info_phone, m.screen)
        PageWidth.DESKTOP ->
            if (m.content > DESKTOP_WIDTH + 1) {
                stringResource(R.string.width_info_desktop_wide, m.content, pct(fit))
            } else {
                stringResource(R.string.width_info_desktop, pct(maxOf(fit, DESKTOP_WIDTH)))
            }
    }
}

/** 把网页里的 viewport 换成按 `width` 排版（字节上改，不管页面用什么编码）。 */
private fun rewriteViewport(bytes: ByteArray, width: Int): ByteArray {
    val text = String(bytes, Charsets.ISO_8859_1)
    val cleaned = Regex("<meta[^>]*name\\s*=\\s*[\"']?viewport[\"']?[^>]*>", RegexOption.IGNORE_CASE).replace(text, "")
    val tag = "<meta name=\"viewport\" content=\"width=$width\">"
    val after = Regex("<head[^>]*>", RegexOption.IGNORE_CASE).find(cleaned)
        ?: Regex("<html[^>]*>", RegexOption.IGNORE_CASE).find(cleaned)
        ?: Regex("<!doctype[^>]*>", RegexOption.IGNORE_CASE).find(cleaned)
    val out = if (after == null) tag + cleaned else cleaned.substring(0, after.range.last + 1) + tag + cleaned.substring(after.range.last + 1)
    return out.toByteArray(Charsets.ISO_8859_1)
}

private fun respond(status: Int, reason: String) =
    WebResourceResponse("text/plain", "utf-8", status, reason, emptyMap(), ByteArrayInputStream(ByteArray(0)))

/** SVG 外面包的一页：一块圆角的底，图铺满它的宽度。棋盘格深浅都用浅的，黑线条看得清。`back` 是页面的底色。 */
private fun svgPage(back: Color): String {
    val color = "#%06x".format(back.toArgb() and 0xFFFFFF)
    return """<!doctype html><meta name="viewport" content="width=device-width"><style>body{margin:0;padding:12px 20px;background:$color}
img{display:block;box-sizing:border-box;width:100%;border-radius:16px;background:repeating-conic-gradient(#efeeea 0 25%,#fff 0 50%) 0 0/18px 18px}</style><img src="?raw">"""
}

/** 主机上的网页文件：资源从 [FILES_HOST] 拦下来经核心读（限在读取范围中），一页内读过的记着。 */
@Composable
private fun FilePageView(nav: FileNav, file: FileRef, width: PageWidth, round: Int, onInfo: (String) -> Unit) {
    val cache = remember(file, round) { ConcurrentHashMap<String, ByteArray>() }
    val back = kuai.bg
    val url = remember(file) {
        Uri.Builder().scheme("https").authority(FILES_HOST).apply { file.path.split('/').forEach { appendPath(it) } }.build().toString()
    }
    PageView(
        url = url,
        width = width,
        round = round,
        // 点到别的文件：叠一页查看它（同电脑版、Markdown 里的链接），返回回到这里
        own = { target ->
            when {
                target.host != FILES_HOST -> false
                (target.path ?: "").trimStart('/') == file.path -> true
                else -> {
                    val path = (target.path ?: "").trim('/')
                    if ((target.path ?: "").endsWith("/")) {
                        nav.push(FilePage.Browse(file.root, rootLabel(file.root), path))
                    } else {
                        nav.push(FilePage.View(fileAt(file.root, path)))
                    }
                    null
                }
            }
        },
        serve = { request, viewport ->
            if (request.url.host != FILES_HOST) return@PageView null
            val path = (request.url.path ?: "").trimStart('/')
            if (request.isForMainFrame && isSvg(path)) {
                return@PageView WebResourceResponse("text/html", "utf-8", 200, "OK", mapOf("Cache-Control" to "no-store"), ByteArrayInputStream(svgPage(back).toByteArray()))
            }
            val bytes = cache[path] ?: runCatching { nav.core.readBlob(nav.host, file.root, path, BLOB_MAX) }.getOrNull()?.let {
                if (it.tooBig) return@PageView respond(413, "Too Large")
                it.bytes.also { bytes -> cache[path] = bytes }
            } ?: return@PageView respond(404, "Not Found")
            val body = if (request.isForMainFrame && viewport > 0) rewriteViewport(bytes, viewport) else bytes
            WebResourceResponse(mimeOf(path), null, 200, "OK", mapOf("Cache-Control" to "no-store"), ByteArrayInputStream(body))
        },
        onInfo = onInfo,
    )
}

/**
 * 一个 WebView：宽度「手机」按屏幕宽排（不认页面的 viewport），「电脑」按 1280 排再缩到一屏，「自动」
 * 照页面自己的，内容比屏幕宽时按内容宽重排、缩到一屏（量过一次再重载，资源都记着）。改 viewport 是在
 * `serve` 交出主页面时（`viewport` 为 0 不改）。别处的网址交给浏览器；页面里点进去的能返回。
 */
@SuppressLint("SetJavaScriptEnabled")
@Composable
private fun PageView(
    url: String,
    width: PageWidth,
    round: Int,
    // 页面里点的链接：true 在这里打开，false 交给浏览器，null 是已经处理了
    own: (Uri) -> Boolean?,
    serve: (WebResourceRequest, Int) -> WebResourceResponse?,
    onInfo: (String) -> Unit,
    onMainError: (() -> Unit)? = null,
) {
    val context = LocalContext.current
    val density = LocalDensity.current.density
    // WebView 的回调里改的状态：不随页面、宽度换实例（回调拿着的是同一个），换的时候在下面清零
    val widen = remember { mutableIntStateOf(0) }
    val measured = remember { mutableStateOf<Measured?>(null) }
    var back by remember { mutableStateOf(false) }
    val viewport = when (width) {
        PageWidth.DESKTOP -> DESKTOP_WIDTH
        PageWidth.AUTO -> widen.intValue
        PageWidth.PHONE -> 0
    }
    val now by rememberUpdatedState(viewport)
    val serveNow by rememberUpdatedState(serve)
    val ownNow by rememberUpdatedState(own)
    val error by rememberUpdatedState(onMainError)
    val auto by rememberUpdatedState(width == PageWidth.AUTO)
    val web = remember {
        WebView(context).apply {
            settings.javaScriptEnabled = true
            settings.domStorageEnabled = true
            settings.allowFileAccess = false
            settings.allowContentAccess = false
            settings.loadWithOverviewMode = true
            settings.builtInZoomControls = true
            settings.displayZoomControls = false
            settings.setSupportZoom(true)
            // 照页面设计的字号排（系统字号调大时 WebView 默认跟着放大文字，原型就走样了），要大用双指缩放
            settings.textZoom = 100
        }
    }
    DisposableEffect(web) {
        web.webViewClient = object : WebViewClient() {
            override fun shouldInterceptRequest(view: WebView, request: WebResourceRequest): WebResourceResponse? =
                serveNow(request, now)

            override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
                when (ownNow(request.url)) {
                    true -> return false
                    false -> openUrl(context, request.url.toString())
                    null -> {}
                }
                return true
            }

            override fun doUpdateVisitedHistory(view: WebView, url: String?, isReload: Boolean) {
                back = view.canGoBack()
            }

            override fun onReceivedError(view: WebView, request: WebResourceRequest, err: WebResourceError) {
                // 重新加载时取消的那次不算
                if (request.isForMainFrame && !err.description.contains("ERR_ABORTED")) error?.invoke()
            }

            override fun onPageFinished(view: WebView, url: String?) {
                view.evaluateJavascript(MEASURE) { result ->
                    val nums = result.trim('[', ']', '"').split(',').mapNotNull { it.trim().toIntOrNull() }
                    if (nums.size < 2) return@evaluateJavascript
                    val screen = (view.width / density).toInt()
                    measured.value = Measured(nums[0], nums[1], screen)
                    // 自动：内容比排版宽，按内容宽重排一次
                    if (auto && widen.intValue == 0 && nums[0] > maxOf(nums[1], screen) + 2) {
                        widen.intValue = nums[0]
                    }
                }
            }
        }
        onDispose {
            web.stopLoading()
            web.destroy()
        }
    }
    fun load(target: String) {
        measured.value = null
        web.settings.useWideViewPort = width != PageWidth.PHONE
        web.loadUrl(target)
    }
    LaunchedEffect(url, width, round) {
        widen.intValue = 0
        load(url)
    }
    // 按内容宽重排：重载现在这一页（转发来的网页可能已经点到别处）
    LaunchedEffect(widen.intValue) { if (widen.intValue > 0) load(web.url ?: url) }
    val m = measured.value
    val text = if (m != null) widthInfo(width, m) else null
    LaunchedEffect(text) { if (text != null) onInfo(text) }
    BackHandler(enabled = back) { web.goBack() }
    // WebView 画的底色会超出自己的范围盖住顶栏：裁到自己的范围
    AndroidView({ web }, Modifier.fillMaxSize().clipToBounds())
}

/** 主机上的本机网址：经主机转发到手机上，在这里打开。 */
@Composable
internal fun WebScreen(nav: FileNav, page: FilePage.Web) {
    BackHandler { nav.pop() }
    val p = kuai
    val parsed = remember(page.url) { Uri.parse(page.url) }
    val port = parsed.port.takeIf { it > 0 } ?: if (parsed.scheme == "https") 443 else 80
    val shown = page.url.substringAfter("://").trimEnd('/')
    val place = "${parsed.host ?: "localhost"}:$port"
    var attempt by remember { mutableIntStateOf(0) }
    var forward by remember { mutableStateOf<WebForward?>(null) }
    // null：正在转发；"" 已转发；别的是没转发成的原因（"-" 是端口上没有服务）
    var state by remember { mutableStateOf<String?>(null) }
    var round by remember { mutableIntStateOf(0) }
    var menu by remember { mutableStateOf(false) }
    var info by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(attempt) {
        state = null
        call { nav.core.forwardUrl(nav.host, page.url) }.fold(
            { forward = it; state = "" },
            { state = it.reason() },
        )
    }
    val shownForward = forward
    DisposableEffect(shownForward) {
        onDispose {
            shownForward?.stop()
            shownForward?.close()
        }
    }
    LaunchedEffect(shownForward) {
        val f = shownForward ?: return@LaunchedEffect
        while (true) {
            delay(2000)
            if (call { f.broken() }.getOrDefault(false)) {
                state = "-"
                break
            }
        }
    }
    fun retry() {
        forward = null
        attempt++
    }
    val sub = nav.hostName + when (state) {
        null -> " · " + stringResource(R.string.forwarding)
        "" -> " · " + stringResource(R.string.forwarded)
        else -> ""
    }
    Column(Modifier.fillMaxSize().statusBarsPadding()) {
        TopBar(shown, { nav.pop() }, sub = sub) {
            if (state == "") BarButton(R.drawable.ic_refresh_cw, stringResource(R.string.refresh)) { round++ }
            BarButton(R.drawable.ic_ellipsis, stringResource(R.string.more)) { menu = true }
        }
        when (val now = state) {
            null -> Column(Modifier.fillMaxWidth().padding(top = 96.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                Sticks(34.dp)
                Spacer(Modifier.height(14.dp))
                Text(stringResource(R.string.forwarding_port, port), color = p.mute, fontSize = 14.5.sp)
            }
            "" -> {
                val f = shownForward
                if (f != null) {
                    val local = remember(f) { Uri.parse(f.url()) }
                    PageView(
                        url = f.url(),
                        width = page.width,
                        round = round,
                        own = { it.host == local.host && it.port == local.port },
                        serve = { request, viewport -> fetchRewritten(request, viewport, local) },
                        onInfo = { info = it },
                        onMainError = { state = "-" },
                    )
                }
            }
            else -> Empty(
                R.drawable.ic_monitor,
                stringResource(R.string.cannot_connect, place),
                if (now == "-") stringResource(R.string.port_no_service, port) else now,
                action = stringResource(R.string.retry),
            ) { retry() }
        }
    }
    if (menu) {
        val clipboard = LocalClipboard.current
        val scope = rememberCoroutineScope()
        Sheet({ menu = false }) {
            if (state == "") WidthRow(page.width, info) { page.width = it }
            MenuRow(R.drawable.ic_copy, stringResource(R.string.copy_url)) {
                copyText(clipboard, scope, page.url)
                menu = false
            }
        }
    }
}

/**
 * 转发来的网页要改 viewport 时，主页面自己去取（带上 WebView 的 Cookie），改好交出去；别的照常由 WebView
 * 去取。
 */
private fun fetchRewritten(request: WebResourceRequest, viewport: Int, local: Uri): WebResourceResponse? {
    if (viewport <= 0 || !request.isForMainFrame || request.method != "GET") return null
    if (request.url.host != local.host || request.url.port != local.port) return null
    return runCatching {
        val conn = URL(request.url.toString()).openConnection() as HttpURLConnection
        request.requestHeaders.forEach { (k, v) -> conn.setRequestProperty(k, v) }
        CookieManager.getInstance().getCookie(request.url.toString())?.let { conn.setRequestProperty("Cookie", it) }
        conn.connectTimeout = 10_000
        conn.readTimeout = 30_000
        val status = conn.responseCode
        val type = conn.contentType ?: "text/html"
        val stream = if (status >= 400) conn.errorStream else conn.inputStream
        val bytes = stream?.use { it.readBytes() } ?: ByteArray(0)
        val mime = type.substringBefore(';').trim()
        val charset = Regex("charset=([^;]+)", RegexOption.IGNORE_CASE).find(type)?.groupValues?.get(1)?.trim()
        val body = if (mime.equals("text/html", ignoreCase = true)) rewriteViewport(bytes, viewport) else bytes
        val headers = conn.headerFields.filterKeys { it != null && !it.equals("content-length", true) && !it.equals("content-encoding", true) }
            .mapValues { it.value.joinToString(", ") }
        conn.headerFields["Set-Cookie"]?.forEach { CookieManager.getInstance().setCookie(request.url.toString(), it) }
        WebResourceResponse(mime, charset, status, conn.responseMessage?.ifEmpty { "OK" } ?: "OK", headers, ByteArrayInputStream(body))
    }.getOrNull()
}
