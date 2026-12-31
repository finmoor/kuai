package io.github.finmoor.kuai.ui

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.keyframes
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.dropShadow
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.LinearGradientShader
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.ui.graphics.ShaderBrush
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.clipPath
import androidx.compose.ui.graphics.drawscope.rotate
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.graphics.drawscope.withTransform
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.shadow.Shadow
import androidx.compose.ui.graphics.vector.PathParser
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.DpOffset
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.offset
import androidx.compose.ui.unit.sp
import androidx.compose.ui.zIndex
import io.github.finmoor.kuai.R
import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.max
import kotlin.math.sin
import kotlinx.coroutines.delay

// 各页共用的部件，尺寸照原型的 phone.css。只有一层：不套卡片，不用分隔线分组；看内容的一律是一块圆角的面。每行右边只有
// 一格。

/** 页面两边留的宽度 */
val EDGE = 24.dp

/** 在弹层里：底色是 `pop`，深色的比页面亮，选中的淡一点 */
internal val LocalRaised = staticCompositionLocalOf { false }

/** 选中的底。 */
internal val picked: Color
    @Composable get() = if (LocalRaised.current) kuai.selPop else kuai.sel

// ---------------- 面 ----------------

// 边都画在里面，不占地方。浅色里面和页面都是白的，靠边分开；深色的面没有边。

/** 输入框、药丸、点开来选的按钮：底色和一圈细线；`focused`：正在输入，一圈主色。 */
@Composable
internal fun Modifier.well(shape: Shape, focused: Boolean = false): Modifier =
    clip(shape).background(kuai.field).border(if (focused) 1.5.dp else 1.dp, if (focused) kuai.focus else kuai.hair, shape)

/** 卡片、提示条。 */
@Composable
internal fun Modifier.face(shape: Shape): Modifier = clip(shape).background(kuai.field).border(1.dp, kuai.face, shape)

/** 看内容的面：代码、命令的输出、对比。 */
@Composable
internal fun Modifier.sheetFace(shape: Shape): Modifier = clip(shape).background(kuai.code).border(1.dp, kuai.face, shape)

/** 「选一个」里选中的药丸、卡片：淡底和一圈主色。 */
@Composable
internal fun Modifier.pickedFace(shape: Shape): Modifier = background(picked, shape).border(1.5.dp, kuai.pri, shape)

/** 一整块面分成几段画时的一段：头一段、末一段收圆角，边接得上。 */
@Composable
internal fun Modifier.slab(first: Boolean, last: Boolean, radius: Dp, color: Color = kuai.field): Modifier {
    val line = kuai.face
    val (top, bottom) = (if (first) radius else 0.dp) to (if (last) radius else 0.dp)
    return clip(RoundedCornerShape(top, top, bottom, bottom)).background(color).drawBehind {
        // 没收圆角的一头画到外面去，被裁掉；线一半在外面，剩下 1 宽
        val round = radius.toPx()
        val from = if (first) 0f else -round * 2
        val to = if (last) size.height else size.height + round * 2
        drawRoundRect(line, Offset(0f, from), Size(size.width, to - from), CornerRadius(round), style = Stroke(2.dp.toPx()))
    }
}

// ---------------- 按下的样子 ----------------

/** 圆的、长条的按钮：按下缩一点。放在最前面，连底色一起缩。 */
@Composable
internal fun Modifier.tap(
    label: String? = null,
    enabled: Boolean = true,
    shape: Shape = CircleShape,
    role: Role = Role.Button,
    onLong: (() -> Unit)? = null,
    onClick: () -> Unit,
): Modifier {
    val source = remember { MutableInteractionSource() }
    val pressed by source.collectIsPressedAsState()
    val focused by source.collectIsFocusedAsState()
    val size by animateFloatAsState(if (pressed) 0.95f else 1f, tween(180), label = "tap")
    return graphicsLayer { scaleX = size; scaleY = size }
        .then(if (focused) Modifier.border(2.dp, kuai.act, shape) else Modifier)
        .combinedClickable(source, indication = null, enabled = enabled, role = role, onLongClick = onLong, onClick = onClick)
        .then(if (label != null) Modifier.semantics { contentDescription = label } else Modifier)
}

/** 能点开的一段字（文件名）下面淡淡的一道线。 */
@Composable
internal fun Modifier.underlined(): Modifier {
    val color = kuai.ul
    return drawBehind { drawRect(color, Offset(0f, size.height - 2.dp.toPx()), Size(size.width, 1.dp.toPx())) }
}

/** 一行按下时，下面垫一块圆角的底，两边比行窄 10。 */
@Composable
internal fun Modifier.rowTap(
    enabled: Boolean = true,
    role: Role? = null,
    onLong: (() -> Unit)? = null,
    onClick: () -> Unit,
): Modifier {
    val source = remember { MutableInteractionSource() }
    return pressed(source).combinedClickable(source, indication = null, enabled = enabled, role = role, onLongClick = onLong, onClick = onClick)
}

@Composable
private fun Modifier.pressed(source: MutableInteractionSource): Modifier {
    val pressed by source.collectIsPressedAsState()
    val focused by source.collectIsFocusedAsState()
    val shown by animateFloatAsState(if (pressed || focused) 1f else 0f, tween(150), label = "row")
    val color = kuai.hov
    return drawBehind { if (shown > 0f) rowFace(color, shown) }
}

/** 选中的一行：主色的淡底，形状同按下的。 */
@Composable
private fun Modifier.pickedRow(): Modifier {
    val color = picked
    return drawBehind { rowFace(color) }
}

/** 一行下面垫的圆角底，两边比行窄 10。 */
private fun DrawScope.rowFace(color: Color, alpha: Float = 1f) {
    val side = 10.dp.toPx()
    val top = 1.dp.toPx()
    drawRoundRect(color, Offset(side, top), Size(size.width - side * 2, size.height - top * 2), CornerRadius(15.dp.toPx()), alpha = alpha)
}

// ---------------- 浮着的控件 ----------------

/** 浮着的控件的底：半透明的底色，从左上亮到右下的描边，影子。`waits`：等人回答的，琥珀的淡底和边。 */
@Composable
internal fun Modifier.glass(shape: Shape, waits: Boolean = false): Modifier {
    val p = kuai
    val edge = remember(p) { edgeOf(p) }
    val base = dropShadow(shape, Shadow(radius = 26.dp, color = p.sh, offset = DpOffset(0.dp, 8.dp))).clip(shape)
    return when (waits) {
        true -> base.background(p.wbg).border(1.dp, p.wface, shape)
        false -> base.background(p.gl.compositeOver(p.bg)).border(1.dp, edge, shape)
    }
}

/** 描边：158 度的渐变，两头亮、中间暗。 */
private fun edgeOf(p: Palette) = object : ShaderBrush() {
    override fun createShader(size: Size): androidx.compose.ui.graphics.Shader {
        val angle = Math.toRadians(158.0)
        val x = sin(angle).toFloat()
        val y = -cos(angle).toFloat()
        val half = (abs(size.width * x) + abs(size.height * y)) / 2
        val middle = Offset(size.width / 2, size.height / 2)
        return LinearGradientShader(
            middle - Offset(x * half, y * half),
            middle + Offset(x * half, y * half),
            listOf(p.e1, p.e2, p.e2, p.e3),
            listOf(0f, 0.34f, 0.66f, 1f),
        )
    }
}

/** 圆的图标按钮是哪一种：浮着的，一屏只有一个的实心的，行尾没有底色的。 */
internal enum class Round { GLASS, MAIN, BARE }

@Composable
internal fun RoundButton(
    icon: Int,
    label: String,
    modifier: Modifier = Modifier,
    kind: Round = Round.GLASS,
    size: Dp = 48.dp,
    iconSize: Dp = 21.dp,
    enabled: Boolean = true,
    busy: Boolean = false,
    onClick: () -> Unit,
) {
    val p = kuai
    val fill = when (kind) {
        Round.GLASS -> Modifier.glass(CircleShape)
        Round.MAIN -> if (enabled) {
            Modifier.dropShadow(CircleShape, Shadow(radius = 26.dp, color = p.sh, offset = DpOffset(0.dp, 8.dp))).background(p.pri, CircleShape)
        } else {
            Modifier.background(p.f2, CircleShape)
        }
        Round.BARE -> Modifier
    }
    Box(modifier.tap(label, enabled && !busy, onClick = onClick).size(size).then(fill), contentAlignment = Alignment.Center) {
        val tint = when {
            !enabled -> p.dim
            kind == Round.MAIN -> p.on
            kind == Round.BARE -> p.dim
            else -> p.fg
        }
        if (busy) Sticks(iconSize) else Ico(icon, tint, iconSize)
    }
}

/** 几个图标合成一块胶囊，里面放 [BarButton]；一个也没有时不画。 */
@Composable
internal fun Capsule(content: @Composable RowScope.() -> Unit) {
    Row(
        Modifier
            .graphicsLayer { alpha = if (size.width < 1f) 0f else 1f }
            .glass(CircleShape)
            .layout { inner, constraints ->
                val side = 4.dp.roundToPx()
                val got = inner.measure(constraints.offset(horizontal = -side * 2))
                // 只有一个图标时是圆的
                val width = maxOf(if (got.width > got.height + side) got.width + side * 2 else 0, got.height)
                if (got.width == 0) layout(0, 0) {} else layout(width, got.height) { got.place((width - got.width) / 2, 0) }
            },
        verticalAlignment = Alignment.CenterVertically,
        content = content,
    )
}

/** 顶栏胶囊里的一个图标（`dot`：右上角的小点，表示有新的）。 */
@Composable
internal fun BarButton(icon: Int, label: String, dot: Boolean = false, busy: Boolean = false, onClick: () -> Unit) {
    val p = kuai
    val height = if (isLandscape()) 42.dp else 48.dp
    Box(
        Modifier.tap(label, enabled = !busy, onClick = onClick).size(if (narrow()) 38.dp else 44.dp, height),
        contentAlignment = Alignment.Center,
    ) {
        if (busy) Sticks(20.dp) else Ico(icon, p.fg, 20.dp)
        if (dot) Box(Modifier.align(Alignment.TopEnd).padding(top = 11.dp, end = 9.dp).size(8.dp).background(p.ndot, CircleShape))
    }
}

// ---------------- 顶栏 ----------------

/** 一页的顶栏：返回（`close` 时是关闭）、标题和下面一行小字，右边是合成一块的几个 [BarButton]。`lead` 在标题左边。横屏时
 * 矮一些、标题和小字排在一行，输入法弹出着时收起。 */
@Composable
internal fun TopBar(
    title: String,
    onBack: () -> Unit,
    close: Boolean = false,
    sub: String? = null,
    lead: (@Composable () -> Unit)? = null,
    mark: (@Composable () -> Unit)? = null,
    onHoldSub: (() -> Unit)? = null,
    trail: (@Composable RowScope.() -> Unit)? = null,
) {
    if (headerHidden()) return
    val touch = remember { MutableInteractionSource() }
    val held = if (onHoldSub == null) Modifier else Modifier.combinedClickable(touch, indication = null, onLongClick = onHoldSub) {}
    val (land, narrow) = isLandscape() to narrow()
    val edge = if (narrow) 14.dp else 20.dp
    // 盖在下面的内容上：影子不被切掉
    Row(
        Modifier.zIndex(1f).fillMaxWidth().padding(start = edge, end = edge, bottom = if (land) 0.dp else 6.dp).heightIn(min = if (land) 48.dp else 56.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(if (narrow) 9.dp else 12.dp),
    ) {
        RoundButton(
            if (close) R.drawable.ic_x else R.drawable.ic_arrow_left,
            stringResource(if (close) R.string.close else R.string.back),
            size = if (land) 42.dp else 48.dp,
            onClick = onBack,
        )
        lead?.invoke()
        if (land) {
            Row(Modifier.weight(1f), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                HeadTitle(title, Modifier.alignByBaseline().weight(1f, fill = false))
                mark?.let { Box(Modifier.align(Alignment.CenterVertically)) { it() } }
                if (!sub.isNullOrEmpty()) HeadSub(sub, Modifier.alignByBaseline().weight(1f, fill = false).then(held))
            }
        } else {
            Column(Modifier.weight(1f)) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    HeadTitle(title, Modifier.weight(1f, fill = false))
                    mark?.invoke()
                }
                if (!sub.isNullOrEmpty()) HeadSub(sub, held)
            }
        }
        if (trail != null) Capsule(trail)
    }
}

@Composable
private fun HeadTitle(text: String, modifier: Modifier) {
    Text(
        text,
        color = kuai.fg,
        fontSize = 17.sp,
        lineHeight = 23.sp,
        fontWeight = FontWeight.SemiBold,
        maxLines = 1,
        overflow = TextOverflow.Ellipsis,
        modifier = modifier.semantics { heading() },
    )
}

@Composable
private fun HeadSub(text: String, modifier: Modifier = Modifier) {
    Text(text, color = kuai.mute, fontSize = 13.sp, lineHeight = 18.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = modifier)
}

// ---------------- 行 ----------------

/** 往两边让出来 `by`：自己带着边距的行放在带边距的表单里，和框对齐。 */
internal fun Modifier.outdent(by: Dp = EDGE) = layout { inner, constraints ->
    val out = by.roundToPx()
    val got = inner.measure(constraints.offset(horizontal = out * 2))
    layout(got.width - out * 2, got.height) { got.place(-out, 0) }
}

/** 占这一行剩下的宽度最多这么多：右边一格长了自己省略，不把标题挤没。 */
internal fun Modifier.atMost(share: Float) = layout { inner, constraints ->
    val got = inner.measure(constraints.copy(minWidth = 0, maxWidth = (constraints.maxWidth * share).toInt()))
    layout(got.width, got.height) { got.place(0, 0) }
}

/**
 * 一行：图标（`icon`，或者 `lead` 自己画）、标题、下面一句（`subLines` 行），右边一格。图标在页面上带一点主色（`tint` 换成
 * 别的），弹层里是灰的。`on`：选中的，垫一块淡底；`off`：淡一档；`onLong`：长按；`beside`：标题后面跟着的小标记；`whole`：标题先占够，
 * 标记（用 `weight`）用剩下的。
 */
@Composable
internal fun RowItem(
    title: String,
    modifier: Modifier = Modifier,
    sub: String = "",
    subLines: Int = 1,
    subColor: Color? = null,
    lines: Int = 1,
    size: TextUnit = TextUnit.Unspecified,
    icon: Int = 0,
    tint: Color? = null,
    lead: (@Composable () -> Unit)? = null,
    on: Boolean = false,
    off: Boolean = false,
    danger: Boolean = false,
    enabled: Boolean = true,
    beside: (@Composable RowScope.() -> Unit)? = null,
    whole: Boolean = false,
    subLead: (@Composable () -> Unit)? = null,
    onLong: (() -> Unit)? = null,
    onClick: (() -> Unit)? = null,
    trail: (@Composable RowScope.() -> Unit)? = null,
) {
    val p = kuai
    Row(
        modifier
            .fillMaxWidth()
            .then(if (on) Modifier.pickedRow() else Modifier)
            .then(if (onClick != null) Modifier.rowTap(enabled, onLong = onLong, onClick = onClick) else Modifier)
            .heightIn(min = if (sub.isEmpty()) 48.dp else 62.dp)
            .padding(horizontal = EDGE, vertical = if (sub.isEmpty()) 4.dp else 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        val color = if (danger) p.bad else if (off || !enabled) p.dim else p.fg
        when {
            lead != null -> Box(Modifier.widthIn(min = 22.dp), contentAlignment = Alignment.Center) { lead() }
            icon != 0 -> Box(Modifier.widthIn(min = 22.dp), contentAlignment = Alignment.Center) {
                Ico(icon, if (danger) p.bad else if (off || !enabled) p.dim else tint ?: if (LocalRaised.current) p.mute else p.ico, 20.dp)
            }
        }
        Column(Modifier.weight(1f)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                val room = if (whole) Modifier else Modifier.weight(1f, fill = false)
                Text(title, color = color, fontSize = size, maxLines = lines, overflow = TextOverflow.Ellipsis, modifier = room)
                beside?.invoke(this)
            }
            if (sub.isNotEmpty()) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(7.dp)) {
                    subLead?.invoke()
                    Text(
                        sub,
                        color = subColor ?: p.mute,
                        fontSize = 13.5.sp,
                        lineHeight = 19.sp,
                        maxLines = subLines,
                        overflow = if (subLines == 1) TextOverflow.MiddleEllipsis else TextOverflow.Ellipsis,
                    )
                }
            }
        }
        if (trail != null) {
            Row(
                Modifier.atMost(0.62f),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(9.dp),
                content = trail,
            )
        }
    }
}

/** 行尾的字。 */
@Composable
internal fun Tail(text: String, color: Color = kuai.mute) {
    if (text.isNotEmpty()) Text(text, color = color, fontSize = 14.sp, lineHeight = 20.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
}

/** 增删的行数，「+12 −3」；都没有的不画。 */
@Composable
internal fun Counts(added: UInt?, removed: UInt?) {
    val (more, less) = (added ?: 0u) to (removed ?: 0u)
    if (more == 0u && less == 0u) return
    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        if (more > 0u) Text("+$more", color = kuai.ga, fontSize = 13.sp, fontFamily = FontFamily.Monospace, maxLines = 1)
        if (less > 0u) Text("−$less", color = kuai.gd, fontSize = 13.sp, fontFamily = FontFamily.Monospace, maxLines = 1)
    }
}

/** 列表、对比顶上的一行小字：几个文件、增删的行数、状态。 */
@Composable
internal fun SumLine(modifier: Modifier = Modifier, content: @Composable () -> Unit) = FlowRow(
    modifier.fillMaxWidth().padding(start = EDGE, end = EDGE, top = 6.dp, bottom = 12.dp),
    horizontalArrangement = Arrangement.spacedBy(12.dp),
    itemVerticalAlignment = Alignment.CenterVertically,
) { content() }

/** [SumLine] 里的一段字。 */
@Composable
internal fun Sum(text: String, color: Color = kuai.mute, modifier: Modifier = Modifier) {
    if (text.isNotEmpty()) Text(text, color = color, fontSize = 14.5.sp, lineHeight = 23.sp, modifier = modifier)
}

/** 行尾的图标：标志、休眠，淡色小一号。 */
@Composable
internal fun Glyph(icon: Int, tint: Color = kuai.dim) {
    Box(Modifier.widthIn(min = 20.dp), contentAlignment = Alignment.Center) { Ico(icon, tint, 16.dp) }
}

/** 小圆点：新回复是蓝的（`ndot`），等待处理是琥珀的（`wdot`）。`label` 是读屏念的。 */
@Composable
internal fun Dot(color: Color, label: String? = null, size: Dp = 9.dp, modifier: Modifier = Modifier) {
    Box(
        modifier
            .then(if (label != null) Modifier.semantics { contentDescription = label } else Modifier)
            .size(size)
            .background(color, CircleShape),
    )
}

/** 弹层里的一行菜单。`trail`：行尾的小字；`busy`：正在做；`onLong`：长按；`lead`：不画 `icon`，画这个（插件自己的图标）。 */
@Composable
internal fun MenuRow(
    icon: Int,
    text: String,
    lead: (@Composable () -> Unit)? = null,
    danger: Boolean = false,
    checked: Boolean = false,
    trail: String = "",
    busy: Boolean = false,
    onLong: (() -> Unit)? = null,
    onClick: () -> Unit,
) {
    RowItem(text, icon = icon, lead = lead, danger = danger, lines = 2, onLong = onLong, onClick = onClick) {
        Tail(trail)
        if (busy) Sticks(20.dp)
        if (checked) Ico(R.drawable.ic_check, kuai.act, 20.dp)
    }
}

/** 弹层里的一项：图标、名称（`lines` 行）、下面一句（`subLines` 行，多了截断），右边的小图标，选中的垫淡底、打勾。选不了的（`enabled`
 * 是假的）灰着。 */
@Composable
internal fun PickLine(
    title: String,
    on: Boolean,
    lines: Int = 1,
    sub: String = "",
    subLines: Int = 1,
    icon: (@Composable () -> Unit)? = null,
    trail: (@Composable () -> Unit)? = null,
    enabled: Boolean = true,
    onClick: () -> Unit,
) {
    RowItem(title, sub = sub, subLines = subLines, lines = lines, lead = icon, on = on, enabled = enabled, onClick = onClick) {
        trail?.invoke()
        if (on) Ico(R.drawable.ic_check, kuai.act, 20.dp)
    }
}

/** 菜单里两组之间的线（同电脑版右键菜单的分组）。 */
@Composable
internal fun MenuSep() {
    Box(Modifier.fillMaxWidth().padding(horizontal = EDGE, vertical = 8.dp).height(1.dp).background(kuai.line))
}

/** 一组的名称，后面可有一句小字；`trail` 靠右，`onClick` 点整行。 */
@Composable
internal fun SectionLabel(
    text: String,
    note: String = "",
    first: Boolean = false,
    onClick: (() -> Unit)? = null,
    trail: (@Composable () -> Unit)? = null,
) {
    val p = kuai
    Row(
        Modifier
            .fillMaxWidth()
            .then(if (onClick != null) Modifier.clickable(remember { MutableInteractionSource() }, indication = null, onClick = onClick) else Modifier)
            .padding(start = EDGE, end = EDGE, top = if (first) 8.dp else 26.dp, bottom = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Row(Modifier.weight(1f), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(
                text,
                color = p.mute,
                fontSize = 14.sp,
                lineHeight = 20.sp,
                fontWeight = FontWeight.Medium,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f, fill = false).semantics { heading() },
            )
            if (note.isNotEmpty()) Text(note, color = p.dim, fontSize = 14.sp, lineHeight = 20.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.atMost(0.62f))
        }
        if (trail != null) {
            // 按钮比字高：不撑高这一行
            Box(
                Modifier.layout { inner, constraints ->
                    val got = inner.measure(constraints.copy(minHeight = 0))
                    val line = 20.sp.roundToPx()
                    layout(got.width, line) { got.place(0, (line - got.height) / 2) }
                },
            ) { trail() }
        }
    }
}

/** 一段说明。 */
@Composable
internal fun Lead(text: String, modifier: Modifier = Modifier, color: Color = kuai.mute) {
    Text(text, color = color, fontSize = 14.5.sp, lineHeight = 23.sp, modifier = modifier.padding(start = EDGE, end = EDGE, top = 2.dp, bottom = 12.dp))
}

/** 一句提示：图标（`spin`：筷子）和字，能点的后面带文字按钮。 */
@Composable
internal fun Notice(
    icon: Int,
    text: String,
    tint: Color = kuai.wait,
    lines: Int = 5,
    spin: Boolean = false,
    trail: (@Composable RowScope.() -> Unit)? = null,
) = RowItem(text, lines = lines, size = 15.sp, lead = { if (spin) Sticks(20.dp) else Ico(icon, tint, 18.dp) }, trail = trail)

@Composable
internal fun ErrorLine(text: String?) {
    if (!text.isNullOrEmpty()) Text(text, color = kuai.bad, fontSize = 14.sp, lineHeight = 21.sp, modifier = Modifier.padding(horizontal = EDGE, vertical = 6.dp))
}

/** 一行设置：名称（下面可有一句说明）、右边的值；能点的带箭头（[icon] 换成别的图标，如打开网页的）。 */
@Composable
internal fun ValueRow(
    title: String,
    value: String,
    sub: String? = null,
    valueColor: Color? = null,
    icon: Int? = null,
    onClick: (() -> Unit)? = null,
) {
    RowItem(title, sub = sub.orEmpty(), subLines = 3, lines = 2, onClick = onClick) {
        Tail(value, valueColor ?: kuai.mute)
        if (onClick != null) Ico(icon ?: R.drawable.ic_chevron_right, kuai.dim, 16.dp)
    }
}

/** 一行开关：名称，下面可有一句说明；点整行切换。`lead`：不画 `icon`，画这个。 */
@Composable
internal fun SwitchRow(
    title: String,
    on: Boolean,
    sub: String? = null,
    icon: Int = 0,
    lead: (@Composable () -> Unit)? = null,
    enabled: Boolean = true,
    beside: (@Composable RowScope.() -> Unit)? = null,
    onChange: (Boolean) -> Unit,
) {
    val source = remember { MutableInteractionSource() }
    RowItem(
        title,
        Modifier.pressed(source).toggleable(on, source, indication = null, enabled = enabled, role = Role.Switch, onValueChange = onChange),
        sub = sub.orEmpty(),
        subLines = 4,
        lines = 2,
        icon = icon,
        lead = lead,
        enabled = enabled,
        beside = beside,
    ) { Toggle(on, title, enabled, onChange = null) }
}

/** 开关。`onChange` 是空的：点整行切换，它只画。 */
@Composable
internal fun Toggle(on: Boolean, label: String, enabled: Boolean = true, onChange: ((Boolean) -> Unit)?) {
    val p = kuai
    val track by animateColorAsState(if (on) p.pri else p.fg.copy(alpha = 0.20f), tween(200), label = "track")
    val thumb by animateColorAsState(if (on) p.on else p.mute, tween(200), label = "thumb")
    val at by animateDpAsState(if (on) 22.dp else 3.dp, tween(220), label = "at")
    Box(
        Modifier
            .then(
                if (onChange == null) {
                    Modifier
                } else {
                    Modifier
                        .toggleable(on, remember { MutableInteractionSource() }, indication = null, enabled = enabled, role = Role.Switch, onValueChange = onChange)
                        .semantics { contentDescription = label }
                        .padding(vertical = 9.dp)
                },
            )
            .graphicsLayer { alpha = if (enabled) 1f else 0.5f }
            .size(48.dp, 29.dp)
            .background(track, CircleShape),
    ) {
        Box(Modifier.offset(x = at, y = 3.dp).size(23.dp).background(thumb, CircleShape))
    }
}

// ---------------- 按钮、分段、输入框 ----------------

/** 长条按钮是哪一种：描边的，主按钮，危险的，浅底的。 */
internal enum class Kind { PLAIN, MAIN, BAD, SOFT }

/** 长条按钮。`wide`：独占一行，高一些。 */
@Composable
internal fun Btn(
    text: String,
    modifier: Modifier = Modifier,
    kind: Kind = Kind.PLAIN,
    wide: Boolean = false,
    enabled: Boolean = true,
    busy: Boolean = false,
    icon: Int = 0,
    onClick: () -> Unit,
) {
    val p = kuai
    val fill = when {
        !enabled -> Modifier.background(p.f2, CircleShape)
        kind == Kind.MAIN -> Modifier.background(p.pri, CircleShape)
        kind == Kind.BAD -> Modifier.background(p.bad, CircleShape)
        // 实底：页底的按钮下面有内容滚过
        kind == Kind.SOFT -> Modifier.background(p.cur.compositeOver(if (LocalRaised.current) p.pop else p.bg), CircleShape)
        else -> Modifier.border(1.dp, p.fg.copy(alpha = 0.17f), CircleShape)
    }
    val color = when {
        !enabled -> p.dim
        kind == Kind.MAIN -> p.on
        kind == Kind.BAD -> p.bg
        else -> p.fg
    }
    Row(
        modifier
            .then(if (wide) Modifier.fillMaxWidth() else Modifier)
            .tap(enabled = enabled && !busy, onClick = onClick)
            .heightIn(min = if (wide) 52.dp else 48.dp)
            .then(fill)
            .padding(horizontal = if (wide) 14.dp else 18.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally),
    ) {
        if (busy) {
            Sticks(20.dp)
        } else {
            if (icon != 0) Ico(icon, color, 18.dp)
            Text(
                text,
                color = color,
                fontSize = 16.sp,
                fontWeight = if (kind == Kind.MAIN || kind == Kind.BAD) FontWeight.SemiBold else FontWeight.Medium,
                textAlign = TextAlign.Center,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

/** 一排平分的按钮，里面的 [Btn] 各给 `Modifier.weight(1f)`。 */
@Composable
internal fun Btns(modifier: Modifier = Modifier, content: @Composable RowScope.() -> Unit) {
    Row(
        modifier.fillMaxWidth().padding(start = 20.dp, end = 20.dp, top = 14.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        content = content,
    )
}

/** 文字按钮：放在一行字里、行的末尾。 */
@Composable
internal fun TextLink(text: String, color: Color = kuai.act, enabled: Boolean = true, onClick: () -> Unit) {
    Text(
        text,
        color = if (enabled) color else kuai.dim,
        fontSize = 15.sp,
        lineHeight = 22.sp,
        fontWeight = FontWeight.Medium,
        maxLines = 1,
        modifier = Modifier
            .tap(enabled = enabled, shape = RoundedCornerShape(12.dp), onClick = onClick)
            .padding(horizontal = 10.dp, vertical = 10.dp),
    )
}

/** 几段里选一段，平分一行，选中的是主色。`small`：分组标题右边的小号，照字的宽度；`glass`：浮在顶上的，照字的宽度。 */
@Composable
internal fun Segments(
    labels: List<String>,
    at: Int,
    modifier: Modifier = Modifier,
    small: Boolean = false,
    glass: Boolean = false,
    enabled: (Int) -> Boolean = { true },
    onPick: (Int) -> Unit,
) {
    val p = kuai
    val fill = if (glass) Modifier.glass(CircleShape).padding(5.dp) else Modifier.background(p.hov, CircleShape).padding(if (small) 3.dp else 4.dp)
    Row(modifier.then(fill), horizontalArrangement = Arrangement.spacedBy(if (small || glass) 0.dp else 4.dp)) {
        labels.forEachIndexed { i, label ->
            val on = i == at
            val can = enabled(i)
            Box(
                Modifier
                    .then(if (small || glass) Modifier else Modifier.weight(1f))
                    .heightIn(min = if (small) 30.dp else if (glass) 38.dp else 40.dp)
                    .background(if (on) p.pri else Color.Transparent, CircleShape)
                    .selectable(on, remember { MutableInteractionSource() }, indication = null, enabled = can, role = Role.Tab) { onPick(i) }
                    .padding(horizontal = if (small) 14.dp else if (glass) 20.dp else 6.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    label,
                    color = if (on) p.on else if (can) p.mute else p.dim.copy(alpha = 0.5f),
                    fontSize = if (small) 13.5.sp else 15.sp,
                    lineHeight = 20.sp,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

/** 从低到高的几档（思考深度、速度）：放得下的排成一行，放不下的（英文、字号大）排成小牌换行。 */
@Composable
internal fun Levels(items: List<Pair<String, String>>, current: String, onPick: (String) -> Unit) = BoxWithConstraints(Modifier.fillMaxWidth()) {
    val measurer = rememberTextMeasurer()
    val style = LocalTextStyle.current.copy(fontSize = 15.sp)
    val density = LocalDensity.current
    val widest = with(density) { items.maxOf { measurer.measure(it.second, style, maxLines = 1).size.width }.toDp() }
    if ((widest + 18.dp) * items.size + 56.dp <= maxWidth) {
        Segments(items.map { it.second }, items.indexOfFirst { it.first == current }, Modifier.padding(horizontal = EDGE, vertical = 4.dp).fillMaxWidth()) { onPick(items[it].first) }
    } else {
        FlowRow(
            Modifier.fillMaxWidth().padding(start = EDGE, end = EDGE, bottom = 6.dp),
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) { items.forEach { (id, label) -> Tag(label, id == current, boxed = true) { onPick(id) } } }
    }
}

/** 横着一排里选一个的小牌（工作区、种类、工作表）。`boxed`：表单里的，没选中的也有底和细线。 */
@Composable
internal fun Tag(
    text: String,
    on: Boolean,
    modifier: Modifier = Modifier,
    lead: (@Composable () -> Unit)? = null,
    trail: (@Composable () -> Unit)? = null,
    boxed: Boolean = false,
    onClick: () -> Unit,
) {
    val p = kuai
    Row(
        modifier
            .selectable(on, remember { MutableInteractionSource() }, indication = null, role = Role.Tab, onClick = onClick)
            .heightIn(min = 36.dp)
            .then(if (on) Modifier.pickedFace(CircleShape) else if (boxed) Modifier.well(CircleShape) else Modifier)
            .padding(horizontal = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(7.dp),
    ) {
        lead?.invoke()
        Text(text, color = if (on) p.act else p.mute, fontSize = 14.5.sp, lineHeight = 20.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
        trail?.invoke()
    }
}

/** 搜索框。`glass`：浮在底部的一条；在弹层、页面里的是一块圆角的底。`type`：也用来填网址、命令、路径的，弹哪种键盘；
 * 这时输入法不改写打的字。 */
@Composable
internal fun SearchField(
    value: String,
    hint: String,
    icon: Int = R.drawable.ic_search,
    modifier: Modifier = Modifier.padding(start = 20.dp, end = 20.dp, top = 2.dp, bottom = 8.dp),
    glass: Boolean = false,
    type: KeyboardType? = null,
    focus: FocusRequester? = null,
    onDone: (() -> Unit)? = null,
    onChange: (String) -> Unit,
) {
    val p = kuai
    val source = remember { MutableInteractionSource() }
    val focused by source.collectIsFocusedAsState()
    val fill = if (glass) Modifier.focusLine(focused, CircleShape).glass(CircleShape) else Modifier.well(CircleShape, focused)
    BasicTextField(
        value = value,
        onValueChange = onChange,
        singleLine = true,
        textStyle = TextStyle(color = p.fg, fontSize = 17.sp, lineHeight = 24.sp),
        cursorBrush = SolidColor(p.fg),
        interactionSource = source,
        keyboardOptions = KeyboardOptions(
            keyboardType = type ?: KeyboardType.Unspecified,
            autoCorrectEnabled = if (type != null) false else null,
            imeAction = if (onDone == null) ImeAction.Unspecified else ImeAction.Search,
        ),
        keyboardActions = KeyboardActions(onSearch = { onDone?.invoke() }),
        modifier = modifier.fillMaxWidth().then(if (focus != null) Modifier.focusRequester(focus) else Modifier),
        decorationBox = { inner ->
            Row(
                Modifier.fillMaxWidth().heightIn(min = 48.dp).then(fill).padding(start = 18.dp, end = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Ico(icon, p.mute, 19.dp)
                Box(Modifier.weight(1f)) {
                    if (value.isEmpty()) Text(hint, color = p.mute, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    inner()
                }
                if (value.isNotEmpty()) RoundButton(R.drawable.ic_x, stringResource(R.string.clear), kind = Round.BARE, size = 36.dp, iconSize = 16.dp) { onChange("") }
            }
        },
    )
}

/** 浮着的输入框正在输入：里面一圈主色。写在 [glass] 前面，盖住它的描边。 */
@Composable
private fun Modifier.focusLine(focused: Boolean, shape: Shape): Modifier = if (focused) border(1.5.dp, kuai.focus, shape) else this

/** 底下的输入框：浮着的一块，两头是圆按钮。`above`：打字那一行上面的（附的图）；`tools`：给了时分两行，字独占上面一整行，
 * 按钮和它（模型、模式）排在下面，按钮之间的空白也算打字的地方；`small`：横屏和按键排一行时矮一些；`focus` 给外面要用光标的。 */
@Composable
internal fun WriteBox(
    value: TextFieldValue,
    onChange: (TextFieldValue) -> Unit,
    hint: String,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    lines: Int = 6,
    small: Boolean = false,
    mono: Boolean = false,
    focus: FocusRequester? = null,
    keyboard: KeyboardOptions = KeyboardOptions.Default,
    actions: KeyboardActions = KeyboardActions.Default,
    above: @Composable ColumnScope.() -> Unit = {},
    lead: (@Composable () -> Unit)? = null,
    tools: (@Composable RowScope.() -> Unit)? = null,
    trail: @Composable () -> Unit,
) {
    val p = kuai
    val two = tools != null
    val high = if (small) 36.dp else 46.dp
    val style = TextStyle(
        color = p.fg,
        fontSize = if (small) 15.sp else 17.sp,
        lineHeight = if (small) 20.sp else 24.sp,
        fontFamily = if (mono) FontFamily.Monospace else null,
    )
    val shape = RoundedCornerShape(30.dp)
    val touch = remember { MutableInteractionSource() }
    val focused by touch.collectIsFocusedAsState()
    val own = remember { FocusRequester() }
    val cursor = focus ?: own
    val keys = LocalSoftwareKeyboardController.current
    val blank = if (!two || !enabled) Modifier else Modifier.pointerInput(cursor, keys) {
        detectTapGestures {
            cursor.requestFocus()
            keys?.show()
        }
    }
    Column(modifier.fillMaxWidth().focusLine(focused, shape).glass(shape).then(blank).padding(if (small) 4.dp else if (two) 7.dp else 6.dp)) {
        above()
        // 输入框一直是这一行里的这一个：一行、两行换来换去，键盘不收起
        Row(verticalAlignment = Alignment.Bottom) {
            if (!two) lead?.invoke()
            // 整块都是输入框（点留白也能打字），占位的字画在里面
            BasicTextField(
                value = value,
                onValueChange = onChange,
                enabled = enabled,
                singleLine = lines == 1,
                maxLines = lines,
                textStyle = style,
                cursorBrush = SolidColor(p.fg),
                keyboardOptions = keyboard,
                keyboardActions = actions,
                interactionSource = touch,
                modifier = Modifier
                    .weight(1f)
                    .focusRequester(cursor)
                    .padding(start = if (two) 13.dp else if (lead == null) 16.dp else 12.dp, end = if (two) 13.dp else 8.dp),
                decorationBox = { inner ->
                    val around = PaddingValues(top = if (small) 8.dp else 11.dp, bottom = if (small) 8.dp else if (two) 14.dp else 11.dp)
                    Box(Modifier.fillMaxWidth().heightIn(min = high).padding(around), contentAlignment = Alignment.CenterStart) {
                        if (value.text.isEmpty()) Text(hint, color = p.mute, style = style.copy(color = p.mute), maxLines = 1, overflow = TextOverflow.Ellipsis)
                        inner()
                    }
                },
            )
            if (!two) trail()
        }
        if (tools != null) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(7.dp)) {
                lead?.invoke()
                Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(7.dp), content = tools)
                trail()
            }
        }
    }
}

/** 输入框里圆按钮的大小：字和按钮在一行的，两行的，横屏时矮一些的。 */
internal val BUTTON = 46.dp
internal val BUTTON_LOW = 42.dp
internal val BUTTON_SMALL = 36.dp

/** 输入框左边的「+」。 */
@Composable
internal fun PlusButton(label: String, enabled: Boolean, size: Dp = BUTTON, onClick: () -> Unit) {
    val p = kuai
    Box(
        Modifier.tap(label, enabled, onClick = onClick).size(size).background(p.hov, CircleShape),
        contentAlignment = Alignment.Center,
    ) { Ico(R.drawable.ic_plus, if (enabled) p.fg else p.dim, size = if (size == BUTTON_SMALL) 18.dp else 20.dp) }
}

/** 输入框右边的发送、停止、开始：实心的圆，点不了时是浅底；`busy`：正在做。 */
@Composable
internal fun SendButton(label: String, enabled: Boolean, busy: Boolean = false, stop: Boolean = false, size: Dp = BUTTON, onClick: () -> Unit) {
    val p = kuai
    if (busy) return Box(Modifier.size(size), contentAlignment = Alignment.Center) { Sticks(22.dp) }
    Box(
        Modifier.tap(label, enabled, onClick = onClick).size(size).background(if (enabled) p.pri else p.f2, CircleShape),
        contentAlignment = Alignment.Center,
    ) {
        val tint = if (enabled) p.on else p.dim
        if (stop) Box(Modifier.size(13.dp).background(tint, RoundedCornerShape(3.dp))) else Ico(R.drawable.ic_arrow_up, tint, size = if (size == BUTTON_SMALL) 17.dp else 20.dp)
    }
}

/** 表单里输入框、选择框的底：圆角的一块，写着时一圈主色。 */
@Composable
internal fun Modifier.field(focused: Boolean = false): Modifier = well(RoundedCornerShape(17.dp), focused)

/** 表单里一格的名称，后面可有一句小字。 */
@Composable
internal fun FieldName(text: String, note: String = "") {
    Row(Modifier.padding(bottom = 7.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(text, color = kuai.mute, fontSize = 14.5.sp, lineHeight = 20.sp, modifier = Modifier.weight(1f, fill = false).alignByBaseline())
        if (note.isNotEmpty()) Text(note, color = kuai.dim, fontSize = 13.sp, lineHeight = 20.sp, maxLines = 1, modifier = Modifier.alignByBaseline())
    }
}

/** 一块圆角的面：看内容的、要人处理的放在里面。 */
@Composable
internal fun Face(modifier: Modifier = Modifier, radius: Dp = 20.dp, content: @Composable ColumnScope.() -> Unit) {
    Column(modifier.fillMaxWidth().face(RoundedCornerShape(radius)), content = content)
}

// ---------------- 弹层 ----------------

/**
 * 弹层只有这一种：底部面板，四边都圆、不贴边，上面有把手，往下拖或点外面收起。`title` 写在把手下面；`scroll`：内容多了
 * 整个滚（里面有自己滚的列表、底下固定着按钮的不给）；`steady`：内容换了变短也不缩，上面用来切换的那行不跟着跳走；`ground`：
 * 里面是一张张卡片时换一种底色。
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun Sheet(
    onDismiss: () -> Unit,
    title: String = "",
    scroll: Boolean = false,
    trail: (@Composable () -> Unit)? = null,
    steady: Boolean = false,
    ground: Color? = null,
    content: @Composable ColumnScope.() -> Unit,
) {
    val p = kuai
    val tall = remember { intArrayOf(0) }
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = Color.Transparent,
        contentColor = p.fg,
        scrimColor = VEIL,
        shape = RectangleShape,
        dragHandle = null,
        contentWindowInsets = { WindowInsets(0) },
    ) {
        CompositionLocalProvider(LocalRaised provides true) {
            Column(
                Modifier
                    .windowInsetsPadding(WindowInsets.navigationBars.union(WindowInsets.ime))
                    .padding(start = 8.dp, end = 8.dp, bottom = 8.dp)
                    .layout { inner, constraints ->
                        val max = (constraints.maxHeight * 0.86f).toInt()
                        val got = inner.measure(constraints.copy(minHeight = if (steady) minOf(tall[0], max) else 0, maxHeight = max))
                        tall[0] = maxOf(tall[0], got.height)
                        layout(got.width, got.height) { got.place(0, 0) }
                    }
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(32.dp))
                    .background(ground ?: p.pop),
            ) {
                Box(
                    Modifier
                        .align(Alignment.CenterHorizontally)
                        .padding(top = 9.dp, bottom = 10.dp)
                        .size(38.dp, 4.dp)
                        .background(p.fg.copy(alpha = 0.22f), CircleShape),
                )
                if (title.isNotEmpty() || trail != null) {
                    Row(Modifier.fillMaxWidth().padding(start = EDGE, end = EDGE, bottom = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                        Text(
                            title,
                            fontSize = 20.sp,
                            lineHeight = 28.sp,
                            fontWeight = FontWeight.SemiBold,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f).semantics { heading() },
                        )
                        trail?.invoke()
                    }
                }
                Column(
                    Modifier.fillMaxWidth().then(if (scroll) Modifier.verticalScroll(rememberScrollState()).padding(bottom = 22.dp) else Modifier.padding(bottom = 14.dp)),
                    content = content,
                )
            }
        }
    }
}

/** 选一项的弹层：各行是 [PickLine]。里面有自己滚的列表的给 `scroll = false`。 */
@Composable
internal fun PickSheet(title: String, onDismiss: () -> Unit, scroll: Boolean = true, steady: Boolean = false, content: @Composable ColumnScope.() -> Unit) =
    Sheet(onDismiss, title, scroll, steady = steady, content = content)

/** 确认：标题、正文、取消和动作（[danger] 时是红的）。 */
@Composable
internal fun Confirm(title: String, body: String, action: String, danger: Boolean = true, onDismiss: () -> Unit, onConfirm: () -> Unit) {
    Sheet(onDismiss, title, scroll = true) {
        if (body.isNotEmpty()) SheetText(body)
        Btns {
            Btn(stringResource(R.string.cancel), Modifier.weight(1f), onClick = onDismiss)
            Btn(action, Modifier.weight(1f), if (danger) Kind.BAD else Kind.MAIN, onClick = onConfirm)
        }
    }
}

/** 确认框里的正文。 */
@Composable
internal fun SheetText(text: String, color: Color = kuai.mute) {
    Text(text, color = color, fontSize = 15.5.sp, lineHeight = 25.sp, modifier = Modifier.padding(start = EDGE, end = EDGE, bottom = 8.dp))
}

// ---------------- 空的、连不上的 ----------------

/** 空着的、打不开的图标：在一个圆里，主色；`bad` 是红的。 */
@Composable
internal fun EmptyMark(icon: Int, bad: Boolean = false) {
    val p = kuai
    Box(Modifier.background(if (bad) p.del else p.sel, CircleShape).padding(14.dp)) { Ico(icon, if (bad) p.bad else p.act, 28.dp) }
}

/** 列表空着：图标和一句。 */
@Composable
internal fun Blank(icon: Int, text: String) {
    Column(
        Modifier.fillMaxWidth().padding(start = 30.dp, end = 30.dp, top = 96.dp, bottom = 40.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        if (icon != 0) EmptyMark(icon)
        Text(text, color = kuai.mute, textAlign = TextAlign.Center)
    }
}

/** 这一页打不开：图标（没给的画筷子，表示正在连）、一句、原因、按钮，再下面一个文字按钮。 */
@Composable
fun Empty(
    icon: Int,
    title: String,
    body: String? = null,
    bad: Boolean = false,
    action: String? = null,
    onAction: () -> Unit = {},
    more: String? = null,
    onMore: () -> Unit = {},
) {
    val p = kuai
    Column(
        Modifier.fillMaxWidth().padding(start = 30.dp, end = 30.dp, top = 62.dp, bottom = 30.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        if (icon == 0) Sticks(34.dp) else EmptyMark(icon, bad)
        Text(
            title,
            color = p.fg,
            fontSize = 19.sp,
            lineHeight = 28.sp,
            fontWeight = FontWeight.SemiBold,
            textAlign = TextAlign.Center,
            modifier = Modifier.padding(top = 18.dp, bottom = 4.dp),
        )
        if (!body.isNullOrEmpty()) Text(body, color = p.mute, fontSize = 14.5.sp, lineHeight = 23.sp, textAlign = TextAlign.Center)
        if (action != null) Btn(action, Modifier.padding(top = 22.dp), Kind.SOFT, onClick = onAction)
        if (more != null) Box(Modifier.padding(top = 6.dp)) { TextLink(more, onClick = onMore) }
    }
}

// ---------------- 筷子 ----------------

private val STICK = CubicBezierEasing(0.45f, 0f, 0.2f, 1f)

/** 正在运行、正在读：标志里的两根筷子一张一合。 */
@Composable
internal fun Sticks(size: Dp = 22.dp, modifier: Modifier = Modifier) {
    val p = kuai
    // 张开 9 度，合上 -7.6 度，停一会儿再张开
    val turn by rememberInfiniteTransition(label = "sticks").animateFloat(
        9f,
        9f,
        infiniteRepeatable(
            keyframes {
                durationMillis = 1400
                9f at 0 using STICK
                -7.6f at 560
                -7.6f at 812 using STICK
            },
        ),
        label = "turn",
    )
    val (upper, lower) = remember { stick(8.6f) to stick(15.4f) }
    Canvas(modifier.size(size)) {
        val unit = this.size.minDimension / 24f
        scale(unit, Offset.Zero) {
            rotate(turn, Offset(2.6f, 15.4f)) { drawPath(lower, p.sb) }
            rotate(-turn, Offset(2.6f, 8.6f)) { drawPath(upper, p.sa) }
        }
    }
}

/** 标志的几笔（`python tools/make-icon.py paths`，128 见方）：竖笔、斜腿、两根筷子和它们粗的一头。 */
private const val STEM = "M24.2 65V38C24.2 26 30 20 41.4 20H42.2C45.7 20 46.8 21.5 46.8 25.2V60Z"
private const val LEG = "M54 74L70 62L101.5 97.5C105.6 102 104.4 106 99.4 106H89C81.5 106 77.6 104 72.8 98.6Z"
private const val UPPER = "M26.67 60.55L75.65 18.86Q77.63 17.18 79.23 19.23L87.57 29.97Q89.17 32.02 87.04 33.53L34.53 70.65A6.4 6.4 0 0 1 26.67 60.55Z"
private const val LOWER = "M26.81 92.84L92.80 40.83Q94.84 39.22 96.38 41.32L104.42 52.28Q105.96 54.38 103.81 55.84L34.39 103.16A6.4 6.4 0 0 1 26.81 92.84Z"
private const val UPPER_CAP = "M68.87 24.64L75.65 18.86Q77.63 17.18 79.23 19.23L87.57 29.97Q89.17 32.02 87.04 33.53L79.77 38.67Z"
private const val LOWER_CAP = "M85.80 46.34L92.80 40.83Q94.84 39.22 96.38 41.32L104.42 52.28Q105.96 54.38 103.81 55.84L96.45 60.86Z"

/** Kuai 的标志：两根筷子和竖笔、斜腿拼成一个 K。出现时上面那根合两下（下面那根不动，和真拿筷子一样）。 */
@Composable
internal fun Mark(size: Dp) {
    val turn = remember { Animatable(0f) }
    LaunchedEffect(Unit) {
        delay(500)
        repeat(2) {
            turn.animateTo(16f, tween(500, easing = STICK))
            turn.animateTo(0f, tween(460, delayMillis = 140, easing = STICK))
        }
    }
    val shapes = remember { listOf(STEM, LEG, UPPER, UPPER_CAP, LOWER, LOWER_CAP).map { PathParser().parsePathString(it).toPath() } }
    fun fade(from: Long, to: Long, a: Offset, b: Offset) = Brush.linearGradient(listOf(Color(from), Color(to)), a, b)
    val inks = remember {
        listOf(
            fade(0xFFB3A5F0, 0xFF8A75E2, Offset(34f, 20f), Offset(34f, 66f)),
            fade(0xFF3B2793, 0xFF6648D4, Offset(60f, 72f), Offset(96f, 106f)),
            fade(0xFF4A31B4, 0xFF7A60DE, Offset(28f, 70f), Offset(82f, 26f)),
            fade(0xFFDDD4FC, 0xFFC6B8FC, Offset(70f, 18f), Offset(86f, 40f)),
            fade(0xFF4A31B4, 0xFF7A60DE, Offset(28f, 102f), Offset(99f, 48f)),
            fade(0xFFDDD4FC, 0xFFC6B8FC, Offset(88f, 40f), Offset(104f, 62f)),
        )
    }
    Canvas(Modifier.size(size)) {
        // 图案占中间七成，这里画满
        val unit = this.size.minDimension / 90f
        withTransform({
            scale(unit, unit, Offset.Zero)
            translate(-19.4f, -16.7f)
        }) {
            val (stem, leg, upper, cap) = shapes
            val root = Offset(83.4f, 24.6f)
            drawPath(stem, inks[0])
            drawPath(leg, inks[1])
            rotate(turn.value, root) { drawPath(upper, inks[2]) }
            // 交叠的地方颜色更深
            clipPath(stem) { rotate(turn.value, root) { drawPath(upper, Color(0x802F1D86)) } }
            rotate(turn.value, root) { drawPath(cap, inks[3]) }
            drawPath(shapes[4], inks[4])
            drawPath(shapes[5], inks[5])
        }
    }
}

/** 一根筷子：左边粗、右边细，两头是圆的。`y` 是中线，24 格。 */
private fun stick(y: Float) = Path().apply {
    moveTo(2.6f, y - 1.7f)
    lineTo(21.8f, y - 0.9f)
    arcTo(Rect(Offset(21.8f, y), 0.9f), -90f, 180f, false)
    lineTo(2.6f, y + 1.7f)
    arcTo(Rect(Offset(2.6f, y), 1.7f), 90f, 180f, false)
    close()
}

// ---------------- 占用（竖条）、额度（圆环） ----------------

/** 一台主机的占用：三根竖条依次是 CPU、内存、磁盘，各有各的颜色；内存、磁盘快满时变琥珀。 */
@Composable
internal fun LoadBars(cpu: Int?, mem: Int?, disk: Int?, hotMem: Boolean, hotDisk: Boolean) {
    val p = kuai
    Row(horizontalArrangement = Arrangement.spacedBy(3.5.dp)) {
        listOf(Triple(cpu, false, p.cpu), Triple(mem, hotMem, p.mem), Triple(disk, hotDisk, p.disk)).forEach { (part, hot, color) ->
            Canvas(Modifier.size(5.dp, 19.dp).clip(CircleShape)) {
                drawRect(p.fg.copy(alpha = 0.17f))
                val height = size.height * (max(part ?: 0, 8).coerceAtMost(100) / 100f)
                val round = CornerRadius(size.width / 2)
                drawRoundRect(if (hot) p.wdot else color, Offset(0f, size.height - height), Size(size.width, height), round)
            }
        }
    }
}

/** 一条横条：用了百分之几。 */
@Composable
internal fun UsedBar(part: Int?, color: Color, modifier: Modifier = Modifier) {
    val track = kuai.rail
    Canvas(modifier.fillMaxWidth().height(5.dp)) {
        val round = CornerRadius(size.height / 2)
        drawRoundRect(track, cornerRadius = round)
        val share = (part ?: 0).coerceIn(0, 100) / 100f
        if (share > 0) drawRoundRect(color, size = Size(max(size.width * share, size.height), size.height), cornerRadius = round)
    }
}

/** AI 的用量到多少，字换什么颜色：75 起琥珀，用完红，不到是 `calm`。 */
@Composable
internal fun usedColor(used: Int, calm: Color): Color = when {
    used >= 100 -> kuai.bad
    used >= 75 -> kuai.wait
    else -> calm
}

/** 同上，圈和条的：琥珀比字亮一档。 */
@Composable
internal fun usedMark(used: Int, calm: Color): Color = if (used in 75..99) kuai.wdot else usedColor(used, calm)

/** 一圈：上下文用了多少。`calm` 是平时的颜色。 */
@Composable
internal fun Ring(used: Int, calm: Color, size: Dp = 18.dp) {
    val p = kuai
    val track = p.rail
    val color = usedMark(used, calm)
    Canvas(Modifier.size(size)) {
        val width = 2.5.dp.toPx()
        val box = Size(this.size.width - width, this.size.height - width)
        drawArc(track, 0f, 360f, false, Offset(width / 2, width / 2), box, style = Stroke(width))
        val share = if (used > 0) used.coerceIn(3, 100) else 0
        if (share > 0) drawArc(color, -90f, 3.6f * share, false, Offset(width / 2, width / 2), box, style = Stroke(width, cap = androidx.compose.ui.graphics.StrokeCap.Round))
    }
}

/** 内圈的颜色：外圈的淡一档。 */
internal fun innerTint(color: Color) = color.copy(alpha = 0.55f)

/** 双圈：外圈 5 小时，内圈本周（淡一档），没有的那一圈空着；中间放程序的标志。`color` 是这一家的颜色。 */
@Composable
internal fun Rings(outer: Int?, inner: Int?, color: Color, size: Dp = 56.dp, middle: @Composable () -> Unit) {
    val p = kuai
    val colors = listOf(outer to usedMark(outer ?: 0, color), inner to usedMark(inner ?: 0, innerTint(color)))
    Box(Modifier.size(size), contentAlignment = Alignment.Center) {
        Canvas(Modifier.matchParentSize()) {
            val unit = this.size.minDimension / 48f
            val width = 3.6f * unit
            colors.forEachIndexed { i, (used, color) ->
                if (used == null) return@forEachIndexed
                val from = width / 2 + i * width * 1.5f
                val at = Offset(from, from)
                val box = Size(this.size.width - from * 2, this.size.height - from * 2)
                drawArc(p.f2, 0f, 360f, false, at, box, style = Stroke(width))
                val share = if (used > 0) used.coerceIn(3, 100) else 0
                if (share > 0) drawArc(color, -90f, 3.6f * share, false, at, box, style = Stroke(width, cap = androidx.compose.ui.graphics.StrokeCap.Round))
            }
        }
        middle()
    }
}
