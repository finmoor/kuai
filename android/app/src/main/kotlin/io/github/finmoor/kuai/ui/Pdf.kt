package io.github.finmoor.kuai.ui

import android.graphics.Bitmap
import android.graphics.Matrix
import android.graphics.pdf.PdfRenderer
import android.os.ParcelFileDescriptor
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculateCentroid
import androidx.compose.foundation.gestures.calculatePan
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.rememberScrollableState
import androidx.compose.foundation.gestures.scrollable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.wrapContentWidth
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChanged
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import java.io.File
import kotlin.math.roundToInt
import kotlin.math.sqrt
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

/** 最多放大几倍，双击放到几倍 */
private const val MOST = 6f
private const val TWICE = 2.5f

/** 一页最多画这么多像素：再放大就拉伸 */
private const val PIXELS = 9_000_000f

/**
 * 一份 PDF，由系统的 [PdfRenderer] 画。它只认本地文件，先存到手机上（`file`，打开了就删，不会留下）；一次只能开一页，几页
 * 一起要时排队。
 */
internal class PdfDoc(file: File) {
    private val source = ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY).also { file.delete() }
    private val renderer = try {
        PdfRenderer(source)
    } catch (err: Exception) {
        source.close()
        throw err
    }
    private val turn = Mutex()
    private var closed = false

    /** 各页的宽比高 */
    val ratios: List<Float> = (0 until renderer.pageCount).map { at -> renderer.openPage(at).use { it.width.toFloat() / it.height.coerceAtLeast(1) } }

    /** 第 `at` 页画成 `width` 宽（没转的时候的宽），再顺时针转 `turns` 个 90°。关掉了的是 null。 */
    suspend fun draw(at: Int, width: Int, turns: Int): ImageBitmap? = turn.withLock {
        if (closed) return@withLock null
        renderer.openPage(at).use { page ->
            val ratio = ratios[at]
            val wide = minOf(width.toFloat(), sqrt(PIXELS * ratio)).coerceAtLeast(1f)
            val bitmap = Bitmap.createBitmap(wide.roundToInt(), (wide / ratio).roundToInt().coerceAtLeast(1), Bitmap.Config.ARGB_8888)
            bitmap.eraseColor(android.graphics.Color.WHITE)
            page.render(bitmap, null, null, PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY)
            turned(bitmap, turns).asImageBitmap()
        }
    }

    /** 等正画着的画完再关。 */
    suspend fun close() = turn.withLock {
        if (closed) return@withLock
        closed = true
        renderer.close()
        source.close()
    }
}

/** 顺时针转 `turns` 个 90° 的图。 */
internal fun turned(bitmap: Bitmap, turns: Int): Bitmap =
    if (turns % 4 == 0) bitmap else Bitmap.createBitmap(bitmap, 0, 0, bitmap.width, bitmap.height, Matrix().apply { postRotate(turns * 90f) }, true)

/** 一页一页往下滚；双指缩放、放大后左右拖，双击放大或复原。下面浮着第几页和旋转。 */
@Composable
internal fun PdfBody(doc: PdfDoc, list: LazyListState, pad: PaddingValues) {
    val density = LocalDensity.current
    var scale by remember(doc) { mutableFloatStateOf(1f) }
    var left by remember(doc) { mutableFloatStateOf(0f) }
    var turns by remember(doc) { mutableStateOf(0) }
    BoxWithConstraints(Modifier.fillMaxSize().clipToBounds().background(kuai.fg.copy(alpha = 0.07f))) {
        val room = with(density) { maxWidth.toPx() }
        val most = (room * (scale - 1)).coerceAtLeast(0f)
        if (left > most) left = most
        val drag = rememberScrollableState { delta ->
            val to = (left - delta).coerceIn(0f, room * (scale - 1))
            val used = left - to
            left = to
            used
        }
        // 放大到 `to` 倍，`at` 底下的那一点不动
        fun zoom(to: Float, at: Offset, pan: Offset = Offset.Zero) {
            val next = to.coerceIn(1f, MOST)
            val times = next / scale
            left = ((left + at.x) * times - at.x - pan.x).coerceIn(0f, room * (next - 1))
            scale = next
            list.requestScrollToItem(list.firstVisibleItemIndex, ((list.firstVisibleItemScrollOffset + at.y) * times - at.y - pan.y).roundToInt())
        }
        val width = with(density) { (room * scale).toDp() }
        LazyColumn(
            Modifier
                .fillMaxSize()
                .scrollable(drag, Orientation.Horizontal)
                .pointerInput(doc) {
                    awaitEachGesture {
                        // 抢在列表滚动前面看：两根手指的归这里
                        awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
                        do {
                            val event = awaitPointerEvent(PointerEventPass.Initial)
                            if (event.changes.count { it.pressed } >= 2) {
                                val by = event.calculateZoom()
                                val at = event.calculateCentroid(useCurrent = true)
                                if (at != Offset.Unspecified) zoom(scale * by, at, event.calculatePan())
                                event.changes.forEach { if (it.positionChanged()) it.consume() }
                            }
                        } while (event.changes.any { it.pressed })
                    }
                }
                .pointerInput(doc) { detectTapGestures(onDoubleTap = { at -> zoom(if (scale > 1.01f) 1f else TWICE, at) }) },
            state = list,
            contentPadding = pad,
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            items(doc.ratios.size) { at ->
                val ratio = if (turns % 2 == 0) doc.ratios[at] else 1 / doc.ratios[at]
                Box(Modifier.fillMaxWidth().height(width / ratio).wrapContentWidth(Alignment.Start, unbounded = true)) {
                    Box(Modifier.offset { IntOffset(-left.roundToInt(), 0) }.width(width).fillMaxHeight().background(Color.White)) {
                        PdfPage(doc, at, room * scale, turns)
                    }
                }
            }
        }
        val now by remember(doc) { derivedStateOf { shownPage(list) } }
        ViewTools(Modifier.align(Alignment.BottomCenter).padding(bottom = (pad.calculateBottomPadding() - 4.dp).coerceAtLeast(12.dp)), { turns = (turns + it) % 4 }) {
            Text("${now + 1} / ${doc.ratios.size}", color = kuai.fg, fontSize = 14.5.sp, maxLines = 1, modifier = Modifier.padding(start = 16.dp, end = 6.dp))
        }
    }
    DisposableEffect(doc) { onDispose { CoroutineScope(Dispatchers.IO).launch { doc.close() } } }
}

/** 占得最多的那一页。 */
private fun shownPage(list: LazyListState): Int {
    val info = list.layoutInfo
    return info.visibleItemsInfo.maxByOrNull { minOf(it.offset + it.size, info.viewportEndOffset) - maxOf(it.offset, info.viewportStartOffset) }?.index ?: 0
}

/** 一页：缩放停下来再照新的大小画，画好以前先拉伸着看。 */
@Composable
private fun PdfPage(doc: PdfDoc, at: Int, width: Float, turns: Int) {
    var drawn by remember(doc, at, turns) { mutableStateOf<ImageBitmap?>(null) }
    LaunchedEffect(doc, at, turns, width) {
        if (drawn != null) delay(180)
        val wide = if (turns % 2 == 0) width else width / doc.ratios[at]
        withContext(Dispatchers.IO) { runCatching { doc.draw(at, wide.roundToInt(), turns) } }.onSuccess { if (it != null) drawn = it }
    }
    val page = stringResource(R.string.pdf_page, at + 1)
    drawn?.let { Image(it, contentDescription = page, contentScale = ContentScale.FillBounds, modifier = Modifier.fillMaxSize()) }
}

/** 看图、看 PDF 时下面浮着的一条：`lead`，向左、向右转，再是 `trail`。`onTurn` 拿到的是顺时针几个 90°。 */
@Composable
internal fun ViewTools(modifier: Modifier, onTurn: (Int) -> Unit, trail: @Composable () -> Unit = {}, lead: @Composable () -> Unit = {}) {
    Row(modifier.glass(RoundedCornerShape(24.dp)).padding(horizontal = 4.dp), verticalAlignment = Alignment.CenterVertically) {
        lead()
        BarButton(R.drawable.ic_rotate_ccw, stringResource(R.string.rotate_left)) { onTurn(3) }
        BarButton(R.drawable.ic_rotate_cw, stringResource(R.string.rotate_right)) { onTurn(1) }
        trail()
    }
}
