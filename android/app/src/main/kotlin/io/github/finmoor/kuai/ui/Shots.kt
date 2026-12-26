package io.github.finmoor.kuai.ui

import android.util.LruCache
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.ChatHandle
import io.github.finmoor.kuai.front.ImageRef

/** 缩略图一共记这么多字节 */
private const val KEPT = 24 * 1024 * 1024

/** 缩略图的边长（像素），再大的按 2 的倍数缩小；单独摆一张的大一些 */
private const val THUMB = 640
private const val WHOLE = 1280

private val HEIGHT = 112.dp

/** 一个对话里的图：向主机取，缩略图记着，往回翻不用再取。 */
internal class Shots(private val handle: ChatHandle) {
    private val thumbs = object : LruCache<String, ImageBitmap>(KEPT) {
        override fun sizeOf(key: String, value: ImageBitmap) = value.width * value.height * 4
    }

    /** 连上主机的次数：没取到的跟着再取 */
    var turn by mutableIntStateOf(0)

    fun kept(id: String): ImageBitmap? = thumbs.get(id)

    suspend fun read(id: String): Result<ByteArray> = call { handle.image(id) }

    /** 没取到、认不出的是空。 */
    suspend fun thumb(id: String, side: Int): ImageBitmap? = kept(id)
        ?: call { decodeImage(handle.image(id), side)?.first?.asImageBitmap() }.getOrNull()?.also { thumbs.put(id, it) }
}

internal val LocalShots = staticCompositionLocalOf<Shots?> { null }

/** 对话里的几张图：一排缩略图，多了换行，点开看大图。[end]：靠右（用户的话）。 */
@Composable
internal fun ShotRow(images: List<ImageRef>, modifier: Modifier = Modifier, end: Boolean = false) {
    val shots = LocalShots.current ?: return
    FlowRow(
        modifier,
        horizontalArrangement = Arrangement.spacedBy(6.dp, if (end) Alignment.End else Alignment.Start),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        images.forEachIndexed { at, image -> key(image.id) { ShotThumb(shots, images, at) } }
    }
}

/** 折起来的过程下面的一行图：只有一张的摆大，几张的一排、能横着滑，更早的 [hidden] 张合成「+N」。 */
@Composable
internal fun ShotStrip(images: List<ImageRef>, hidden: Int) {
    val shots = LocalShots.current ?: return
    val p = kuai
    val nav = LocalFileNav.current
    if (images.size == 1) {
        ShotThumb(shots, images, 0, Modifier.padding(top = 6.dp, bottom = 10.dp), whole = true)
        return
    }
    Row(
        Modifier.padding(top = 6.dp, bottom = 10.dp).fillMaxWidth().clip(RoundedCornerShape(12.dp)).horizontalScroll(rememberScrollState()),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (hidden > 0) {
            Box(
                Modifier
                    .height(HEIGHT)
                    .width(56.dp)
                    .clip(RoundedCornerShape(12.dp))
                    .background(p.surf)
                    .clickable { nav?.push(FilePage.Shot(shots, images, hidden - 1)) },
                contentAlignment = Alignment.Center,
            ) { Text("+$hidden", color = p.mute, fontSize = 14.sp) }
        }
        for (at in hidden until images.size) key(images[at].id) { ShotThumb(shots, images, at) }
    }
}

/** [images] 里的第 [at] 张，点开能滑到别的几张。[whole]：不裁，占满一行。 */
@Composable
private fun ShotThumb(shots: Shots, images: List<ImageRef>, at: Int, modifier: Modifier = Modifier, whole: Boolean = false) {
    val image = images[at]
    val p = kuai
    val nav = LocalFileNav.current
    var thumb by remember(image.id) { mutableStateOf(shots.kept(image.id)) }
    var failed by remember(image.id) { mutableStateOf(false) }
    var round by remember(image.id) { mutableIntStateOf(0) }
    LaunchedEffect(image.id, shots.turn, round) {
        if (thumb != null) return@LaunchedEffect
        failed = false
        thumb = shots.thumb(image.id, if (whole) WHOLE else THUMB)
        failed = thumb == null
    }
    val shown = thumb
    val ratio = if (shown == null) 1f else shown.width.toFloat() / shown.height
    val size = when {
        // 占满一行；太高的按高度缩窄，本来就小的不放大
        whole && shown != null -> Modifier.widthIn(max = shown.width.dp).heightIn(max = 260.dp).aspectRatio(ratio.coerceIn(0.4f, 6f))
        else -> Modifier.height(HEIGHT).width((HEIGHT * ratio).coerceIn(56.dp, 220.dp))
    }
    Box(
        modifier
            .then(size)
            .clip(RoundedCornerShape(12.dp))
            .background(p.surf)
            .border(1.dp, p.line, RoundedCornerShape(12.dp))
            .clickable(enabled = failed || shown != null) {
                if (shown == null) {
                    round++
                } else {
                    nav?.push(FilePage.Shot(shots, images, at))
                }
            },
        contentAlignment = Alignment.Center,
    ) {
        when {
            shown != null -> Image(
                shown,
                contentDescription = image.name.ifEmpty { stringResource(R.string.image) },
                contentScale = ContentScale.Crop,
                modifier = Modifier.fillMaxSize(),
            )
            failed -> Text(
                stringResource(R.string.image_failed),
                color = p.mute,
                fontSize = 12.5.sp,
                textAlign = TextAlign.Center,
                modifier = Modifier.padding(horizontal = 8.dp),
            )
            else -> Spinner(18.dp)
        }
    }
}
