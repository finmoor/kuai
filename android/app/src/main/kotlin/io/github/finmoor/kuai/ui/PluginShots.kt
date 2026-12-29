package io.github.finmoor.kuai.ui

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.PluginStore
import io.github.finmoor.kuai.front.ImageRef
import io.github.finmoor.kuai.front.StoreShot
import java.util.concurrent.ConcurrentHashMap

/** 封面、介绍里的图的边长（像素），再大的按 2 的倍数缩小 */
private const val SIDE = 900

/** 插件的配图：主机从插件源里取，缩略图记着。取不到的画插件的图标，不提示。 */
internal class PluginShots(store: PluginStore) {
    /** 哪张图是哪个插件源里的 */
    private val from = ConcurrentHashMap<String, String>()
    val all = Shots { id -> store.shot(from[id].orEmpty(), id).bytes }

    fun of(shot: StoreShot): ImageRef {
        from[shot.id] = shot.source
        return ImageRef(shot.id, shot.text)
    }
}

/** 占着图的地方；还没有图、取不到的画 [icon]。[whole]：不裁。 */
@Composable
internal fun PluginCover(shots: PluginShots, shot: StoreShot?, icon: Int, modifier: Modifier, corner: Dp = 14.dp, mark: Dp = 34.dp, whole: Boolean = false) {
    val p = kuai
    val id = shot?.let { shots.of(it).id }
    var shown by remember(id) { mutableStateOf(id?.let { shots.all.kept(it) }) }
    LaunchedEffect(id, shots.all.turn) { if (id != null && shown == null) shown = shots.all.thumb(id, SIDE) }
    val shape = RoundedCornerShape(corner)
    Box(modifier.clip(shape).background(p.hov).border(1.dp, p.line, shape), contentAlignment = Alignment.Center) {
        when (val image = shown) {
            null -> Ico(icon, p.ico, mark)
            else -> Image(
                image,
                contentDescription = null,
                alignment = if (whole) Alignment.Center else Alignment.TopStart,
                contentScale = if (whole) ContentScale.Fit else ContentScale.Crop,
                modifier = Modifier.fillMaxSize(),
            )
        }
    }
}

/** 介绍里的几张：左右滑着看，点了看大图。 */
@Composable
internal fun IntroShots(shots: PluginShots, list: List<StoreShot>, icon: Int, onOpen: (FilePage.Shot) -> Unit) {
    if (list.isEmpty()) return
    val p = kuai
    val images = list.map { shots.of(it) }
    val big = stringResource(R.string.image)
    LazyRow(
        Modifier.fillMaxWidth().padding(top = 6.dp, bottom = 8.dp),
        contentPadding = PaddingValues(horizontal = EDGE),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        itemsIndexed(list, key = { _, one -> one.id }) { at, one ->
            Column(if (list.size == 1) Modifier.fillParentMaxWidth() else Modifier.width(268.dp)) {
                PluginCover(
                    shots,
                    one,
                    icon,
                    Modifier
                        .fillMaxWidth()
                        .aspectRatio(1.6f)
                        .clip(RoundedCornerShape(14.dp))
                        .clickable(onClickLabel = one.text.ifEmpty { big }) { onOpen(FilePage.Shot(shots.all, images, at)) },
                    whole = true,
                )
                if (one.text.isNotEmpty()) {
                    Text(
                        one.text,
                        color = p.mute,
                        fontSize = 13.sp,
                        lineHeight = 19.sp,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.padding(top = 7.dp),
                    )
                }
            }
        }
    }
}
