package io.github.finmoor.kuai.ui

import android.util.LruCache
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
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

/** 缩略图的边长（像素），再大的按 2 的倍数缩小 */
private const val THUMB = 640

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
    suspend fun thumb(id: String): ImageBitmap? = kept(id)
        ?: call { decodeImage(handle.image(id), THUMB)?.first?.asImageBitmap() }.getOrNull()?.also { thumbs.put(id, it) }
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
        images.forEach { image -> key(image.id) { ShotThumb(shots, image) } }
    }
}

@Composable
private fun ShotThumb(shots: Shots, image: ImageRef) {
    val p = kuai
    val nav = LocalFileNav.current
    var thumb by remember(image.id) { mutableStateOf(shots.kept(image.id)) }
    var failed by remember(image.id) { mutableStateOf(false) }
    var round by remember(image.id) { mutableIntStateOf(0) }
    LaunchedEffect(image.id, shots.turn, round) {
        if (thumb != null) return@LaunchedEffect
        failed = false
        thumb = shots.thumb(image.id)
        failed = thumb == null
    }
    val shown = thumb
    val wide = if (shown == null) HEIGHT else (HEIGHT * (shown.width.toFloat() / shown.height)).coerceIn(56.dp, 220.dp)
    Box(
        Modifier
            .height(HEIGHT)
            .width(wide)
            .clip(RoundedCornerShape(12.dp))
            .background(p.surf)
            .clickable(enabled = failed || shown != null) {
                if (shown == null) round++ else nav?.push(FilePage.Shot(image.name) { shots.read(image.id) })
            },
        contentAlignment = Alignment.Center,
    ) {
        when {
            shown != null -> Image(
                shown,
                contentDescription = image.name.ifEmpty { stringResource(R.string.image) },
                contentScale = ContentScale.Crop,
                modifier = Modifier.height(HEIGHT).width(wide),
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
