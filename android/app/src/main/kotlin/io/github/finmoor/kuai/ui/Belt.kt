package io.github.finmoor.kuai.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.wrapContentWidth
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.TransformOrigin
import androidx.compose.ui.graphics.drawscope.withTransform
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.zIndex
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Belt
import io.github.finmoor.kuai.front.Spot
import io.github.finmoor.kuai.front.Tile

// 新建会话选仓库的转台（同网页 belt.tsx）：K 用两根筷子夹着选中的那个，别的排在两边。有哪些、什么先后、什么颜色、画在哪、
// 弹簧走到哪都由核心算（fr-front 的 belt.rs），这里只把宽度、手指交进去，每帧照它给的画。系统关了动画的直接到位。

/** 整块多高：最下面是两边方块的名称 */
internal val BELT_HEIGHT = 240.dp

/** 正中间那一块的边长（和核心一致）、方块顶边离上面多远 */
private val SIZE = 100.dp
private val TOP = 108.dp

/** [tiles] 换了（打开、换了一批）从中间展开。[at]：选着的目录（临时会话是空的）。 */
@Composable
internal fun BeltView(tiles: List<Tile>, at: String, label: String, onPick: (String) -> Unit, modifier: Modifier = Modifier) {
    val calm = still()
    val belt = remember { Belt() }
    DisposableEffect(belt) { onDispose { belt.destroy() } }
    val frames = remember(belt, calm) { Frames(calm, belt::step, belt::settle) }
    LaunchedEffect(frames) { frames.play() }
    val index = tiles.indexOfFirst { it.path == at }.coerceAtLeast(0)
    val paths = tiles.map { it.path }
    val pick by rememberUpdatedState(onPick)
    val now by rememberUpdatedState(tiles)
    BoxWithConstraints(modifier.fillMaxWidth().height(BELT_HEIGHT)) {
        val width = maxWidth.value
        LaunchedEffect(frames, paths) {
            belt.resize(width)
            belt.fill(tiles.size.toUInt(), index.toUInt())
            frames.run()
        }
        LaunchedEffect(frames, index) {
            belt.select(index.toUInt())
            frames.run()
        }
        LaunchedEffect(frames, width) {
            belt.resize(width)
            frames.run()
        }
        val spots by remember(frames) { derivedStateOf { frames.turn.let { belt.spots() } } }
        val touch = Modifier.pointerInput(belt, frames) {
            awaitEachGesture {
                val down = awaitFirstDown(requireUnconsumed = false)
                var last = down.uptimeMillis
                belt.press(down.position.x.toDp().value)
                while (true) {
                    val change = awaitPointerEvent().changes.firstOrNull { it.id == down.id } ?: break
                    if (!change.pressed || change.isConsumed) break
                    if (belt.drag(change.position.x.toDp().value, (change.uptimeMillis - last) / 1000f)) {
                        change.consume()
                        // 关了动画的不走弹簧（走的话会跳回原处），照拖到的画
                        if (calm) frames.redraw() else frames.run()
                    }
                    last = change.uptimeMillis
                }
                belt.release()?.let { to -> now.getOrNull(to.toInt())?.let { pick(it.path) } }
                frames.run()
            }
        }
        Box(Modifier.fillMaxWidth().height(BELT_HEIGHT).selectableGroup().semantics { contentDescription = label }.then(touch)) {
            // 右边的筷子垫在方块下面，左边的压着方块
            Stick(belt, frames, 1, 66.dp, Modifier.zIndex(1f))
            tiles.forEachIndexed { i, tile ->
                val spot = spots.getOrNull(i)
                if (spot != null && spot.alpha > 0f) {
                    Block(tile, spot, on = i == index, Modifier.align(Alignment.TopCenter).zIndex(spot.z.toFloat())) {
                        belt.select(i.toUInt())
                        frames.run()
                        pick(tile.path)
                    }
                }
            }
            Stick(belt, frames, 0, 70.dp, Modifier.zIndex(30f))
            Logo(Modifier.align(Alignment.TopCenter).zIndex(40f))
        }
    }
}

/** 一块：方块和它下面的名称（正中间那块的名称写在转台下面）。 */
@Composable
private fun Block(tile: Tile, spot: Spot, on: Boolean, modifier: Modifier, onClick: () -> Unit) {
    val p = kuai
    Column(
        modifier
            .padding(top = TOP)
            .graphicsLayer {
                translationX = spot.x.dp.toPx()
                alpha = spot.alpha
            }
            .width(SIZE),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Box(
            Modifier
                .size(SIZE)
                .graphicsLayer {
                    val scale = spot.size / SIZE.value
                    scaleX = scale
                    scaleY = scale
                    transformOrigin = TransformOrigin(0.5f, 1f)
                    translationY = -spot.up.dp.toPx()
                }
                .semantics { contentDescription = tile.name }
                .selectable(on, remember { MutableInteractionSource() }, indication = null, role = Role.RadioButton, onClick = onClick),
        ) { Face(tile, SIZE, 26.dp, 34.dp, 44.dp, spot.near) }
        val shown = 1f - spot.near * 2.5f
        if (shown > 0f) {
            Text(
                tile.name,
                color = p.mute,
                fontSize = 13.sp,
                lineHeight = 18.sp,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                textAlign = TextAlign.Center,
                modifier = Modifier.padding(top = 8.dp).wrapContentWidth(unbounded = true).width(spot.label.dp).graphicsLayer { alpha = shown.coerceAtMost(1f) },
            )
        }
    }
}

/** 方块：两色渐变上写首字母；临时会话是对话的图标。[near]：离正中间多近，影子照它。 */
@Composable
private fun Face(tile: Tile, size: Dp, round: Dp, text: Dp, icon: Dp, near: Float) {
    val p = kuai
    val shape = RoundedCornerShape(round)
    val top = colorOf(tile.top)
    val bottom = colorOf(tile.bottom)
    Box(
        Modifier
            .size(size)
            .shadow((near * 18).dp, shape, ambientColor = bottom ?: Color.Black, spotColor = bottom ?: Color.Black)
            .then(
                if (top != null && bottom != null) Modifier.clip(shape).background(Brush.linearGradient(listOf(top, bottom)))
                else Modifier.clip(shape).background(p.pop).border(1.5.dp, p.fg.copy(alpha = 0.2f), shape),
            ),
        contentAlignment = Alignment.Center,
    ) {
        if (tile.mono.isEmpty()) {
            Ico(R.drawable.ic_message_square, p.act, icon)
        } else {
            // 方块里的字不跟着系统字号放大
            val fixed = with(LocalDensity.current) { text.toSp() }
            Text(tile.mono, color = Color.White, fontSize = fixed, lineHeight = fixed, fontWeight = FontWeight.Bold, maxLines = 1)
        }
    }
}

/** 列表里名称前面的小方块。 */
@Composable
internal fun TileChip(tile: Tile) = Face(tile, 24.dp, 7.dp, 10.5.dp, 14.dp, 0f)

private fun colorOf(hex: String): Color? = hex.removePrefix("#").toIntOrNull(16)?.let { Color(it or 0xFF000000.toInt()) }

/** 一根筷子：上粗下尖，颜色同标志；上头藏在 K 后面，绕上端转。[side]：0 是左边的。 */
@Composable
private fun Stick(belt: Belt, frames: Frames, side: Int, long: Dp, modifier: Modifier) {
    Canvas(modifier.fillMaxWidth().height(BELT_HEIGHT)) {
        frames.turn
        val stick = belt.sticks().getOrNull(side) ?: return@Canvas
        val unit = 1.dp.toPx()
        val end = long.toPx()
        val shape = Path().apply {
            moveTo(-5 * unit, 0f)
            lineTo(5 * unit, 0f)
            lineTo(2.6f * unit, end - 3 * unit)
            quadraticTo(2.4f * unit, end, 0f, end)
            quadraticTo(-2.4f * unit, end, -2.6f * unit, end - 3 * unit)
            close()
        }
        withTransform({
            translate(size.width / 2 + stick.x * unit, 48 * unit)
            rotate(stick.turn, Offset.Zero)
            translate(0f, stick.y * unit)
        }) {
            drawPath(shape, Brush.verticalGradient(listOf(Color(0xFF7A60DE), Color(0xFF4A31B4)), startY = 0f, endY = end))
        }
    }
}

/** 图标：浅底上的 K。 */
@Composable
private fun Logo(modifier: Modifier) {
    val shape = RoundedCornerShape(16.dp)
    Box(
        modifier.size(62.dp).shadow(6.dp, shape).clip(shape).background(Brush.verticalGradient(listOf(Color.White, Color(0xFFEBE6FC)))),
        contentAlignment = Alignment.Center,
    ) { Mark(46.dp) }
}
