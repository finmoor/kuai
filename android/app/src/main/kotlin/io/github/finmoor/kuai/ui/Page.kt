package io.github.finmoor.kuai.ui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.BringIntoViewSpec
import androidx.compose.foundation.gestures.LocalBringIntoViewSpec
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.SubcomposeLayout
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.floor

// 一页的骨架：顶栏和底部的控件浮在内容上面，内容滑到它们下面时渐隐。首页的顶栏、底部的标签也在这里。

private enum class Part { HEAD, FOOT, BODY, OVER }

/** 内容在顶栏下面、底部控件上面再渐隐多长 */
private val UNDER_HEAD = 26.dp
private val OVER_FOOT = 30.dp

/** 顶栏里标题下面、底部控件的上沿往里多少起完全看不见 */
private val HEAD_CLEAR = 12.dp
private val FOOT_CLEAR = 22.dp

/**
 * 一页：`head` 是顶栏，`foot` 是底部的控件（让开导航栏、输入法），都浮着；`content` 占满整页，拿到的是给它们让出来的上下
 * 边距，自己滚动的把它放进内容里。底部的最高到顶栏下面：里面能滚的给 `weight`。`over`：另外浮在内容上的小按钮，不渐隐，拿到
 * 的是顶栏、底部控件占的高。
 */
@Composable
internal fun Page(
    modifier: Modifier = Modifier,
    head: @Composable () -> Unit,
    foot: (@Composable () -> Unit)? = null,
    over: (@Composable BoxScope.(PaddingValues) -> Unit)? = null,
    content: @Composable (PaddingValues) -> Unit,
) {
    val color = kuai.bg
    SubcomposeLayout(modifier.fillMaxSize().background(color)) { constraints ->
        val free = constraints.copy(minWidth = constraints.maxWidth, minHeight = 0)
        // 空的 pointerInput：浮着的这两块接住点按，不落到下面看不见的行上
        val upper = subcompose(Part.HEAD) { Box(Modifier.pointerInput(Unit) {}.statusBarsPadding()) { head() } }.map { it.measure(free) }
        val top = upper.maxOfOrNull { it.height } ?: 0
        val room = free.copy(maxHeight = (constraints.maxHeight - top).coerceAtLeast(0))
        val lower = subcompose(Part.FOOT) {
            if (foot != null) {
                Box(
                    Modifier
                        .pointerInput(Unit) {}
                        .windowInsetsPadding(WindowInsets.navigationBars.union(WindowInsets.ime))
                        .wide()
                        .padding(start = 20.dp, end = 20.dp, bottom = 16.dp),
                ) { foot() }
            } else {
                Spacer(Modifier.navigationBarsPadding().padding(bottom = 24.dp))
            }
        }.map { it.measure(room) }
        val bottom = lower.maxOfOrNull { it.height } ?: 0
        val body = subcompose(Part.BODY) {
            val more = if (foot == null) 0.dp else OVER_FOOT + 4.dp
            Box(
                Modifier.fillMaxSize().fade(
                    color,
                    // 顶栏归外面那一页的：紧挨着它的一小截也渐隐
                    if (top == 0) 18.dp.toPx() else top + UNDER_HEAD.toPx(),
                    if (foot == null) 0f else bottom + OVER_FOOT.toPx(),
                ),
            ) { content(PaddingValues(top = top.toDp() + 12.dp, bottom = bottom.toDp() + more)) }
        }.map { it.measure(constraints) }
        val floats = subcompose(Part.OVER) {
            if (over != null) Box(Modifier.fillMaxSize()) { over(PaddingValues(top = top.toDp(), bottom = bottom.toDp())) }
        }.map { it.measure(constraints) }
        layout(constraints.maxWidth, constraints.maxHeight) {
            body.forEach { it.place(0, 0) }
            floats.forEach { it.place(0, 0) }
            upper.forEach { it.place(0, 0) }
            lower.forEach { it.place(0, constraints.maxHeight - it.height) }
        }
    }
}

/** 自己滚动的内容的边距：上下让开浮着的，横屏时两边限宽居中（[sideOf]）；`extra` 是内容自己的边距。 */
internal fun PaddingValues.wideIn(width: Dp, extra: Dp = 0.dp): PaddingValues {
    val side = sideOf(width) + extra
    return PaddingValues(side, calculateTopPadding(), side, calculateBottomPadding())
}

/** 不跟着滚的内容（正在读、出错、网页、表格）：排在顶栏下面、底部的控件上面。 */
@Composable
internal fun Below(pad: PaddingValues, content: @Composable ColumnScope.() -> Unit) =
    Column(Modifier.fillMaxSize().padding(top = pad.calculateTopPadding(), bottom = pad.calculateBottomPadding()), content = content)

/** 一页从上往下滚的内容：从顶栏下面滚过，横屏时限宽居中；各行自己带边距。 */
@Composable
internal fun Rolling(pad: PaddingValues, scroll: ScrollState = rememberScrollState(), content: @Composable ColumnScope.() -> Unit) =
    Column(Modifier.fillMaxSize().verticalScroll(scroll).padding(pad).wide(), content = content)

/** 终端在中间的一页：一行都不能盖住，排在顶栏下面、底部的控件上面。 */
@Composable
internal fun TermPage(head: @Composable () -> Unit, foot: (@Composable () -> Unit)? = null, content: @Composable () -> Unit) {
    Column(Modifier.fillMaxSize().background(kuai.bg).statusBarsPadding()) {
        head()
        Box(Modifier.weight(1f)) { content() }
        if (foot != null) Box(Modifier.navigationBarsPadding().wide().padding(start = 20.dp, end = 20.dp, top = 10.dp, bottom = 16.dp)) { foot() }
    }
}

/** 一页表单：内容从顶栏下面滚过；正填的那一格滚到看得见的地方，输入法弹出来也跟着。底下到浮着的按钮为止，不从它们后面过：
 * 滚动区跟着输入法变矮，才知道要滚。 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun FormBody(pad: PaddingValues, content: @Composable ColumnScope.() -> Unit) {
    val top = pad.calculateTopPadding()
    val under = OVER_FOOT + 4.dp
    val spec = with(LocalDensity.current) { InView(top.toPx(), under.toPx()) }
    CompositionLocalProvider(LocalBringIntoViewSpec provides spec) {
        Column(
            Modifier
                .fillMaxSize()
                .padding(bottom = (pad.calculateBottomPadding() - under).coerceAtLeast(0.dp))
                .verticalScroll(rememberScrollState())
                .padding(top = top, bottom = under)
                .wide()
                .padding(horizontal = EDGE),
            content = content,
        )
    }
}

/** 滚到看得见的地方：上面 `top`、下面 `bottom` 这么高的算看不见。 */
@OptIn(ExperimentalFoundationApi::class)
private data class InView(val top: Float, val bottom: Float) : BringIntoViewSpec {
    override fun calculateScrollDistance(offset: Float, size: Float, containerSize: Float): Float {
        val above = offset - top
        val below = offset + size - (containerSize - bottom)
        return when {
            above >= 0 && below <= 0 -> 0f
            // 比看得见的还高：不动
            above < 0 && below > 0 -> 0f
            abs(above) < abs(below) -> above
            else -> below
        }
    }
}

/** 底部正中浮着的一块（两面切换）。 */
@Composable
internal fun FootMiddle(content: @Composable () -> Unit) = Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) { content() }

/** 顶上 `top`、底下 `bottom` 这么高的一截：越靠边越淡。只叠渐变，不模糊：差别很小，滑动时却要每帧多画两遍，模拟器的软件渲染
 * 还会崩。全透明的那一行不画：正好落在渐变的边界上，有的机器会画成实底，露出一道线。 */
private fun Modifier.fade(color: Color, top: Float, bottom: Float) = drawWithContent {
    drawContent()
    val clear = color.copy(alpha = 0f)
    if (top > 0f) {
        val from = (top - (UNDER_HEAD + HEAD_CLEAR).toPx()).coerceAtLeast(0f) / top
        val stops = arrayOf(0f to color, from to color, from + (1 - from) * 0.45f to color.copy(alpha = 0.78f), 1f to clear)
        drawRect(Brush.verticalGradient(*stops, endY = top), size = Size(size.width, floor(top) - 1f))
    }
    if (bottom > 0f) {
        val from = size.height - bottom
        val stops = arrayOf(0f to clear, OVER_FOOT.toPx() / bottom to color.copy(alpha = 0.72f), ((OVER_FOOT + FOOT_CLEAR).toPx() / bottom).coerceAtMost(1f) to color, 1f to color)
        val first = ceil(from) + 1f
        drawRect(Brush.verticalGradient(*stops, startY = from, endY = size.height), Offset(0f, first), Size(size.width, size.height - first))
    }
}

/** 首页的顶栏：左边是标题，右边是合成一块的几个 [BarButton]。`middle` 在它们中间；`floats`：标题也浮着，两边一样宽。 */
@Composable
internal fun HomeBar(title: @Composable RowScope.() -> Unit, floats: Boolean = false, middle: @Composable () -> Unit = {}, trail: (@Composable RowScope.() -> Unit)? = null) {
    Row(
        Modifier.wide().fillMaxWidth().heightIn(min = 56.dp).padding(start = if (floats) 20.dp else 24.dp, end = 20.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically, content = title)
        middle()
        if (trail != null) Capsule(trail)
    }
}

/** 一个标签的大标题。 */
@Composable
internal fun RootTitle(text: String) {
    Text(
        text,
        color = kuai.fg,
        fontSize = 24.sp,
        lineHeight = 34.sp,
        fontWeight = FontWeight.SemiBold,
        maxLines = 1,
        overflow = TextOverflow.Ellipsis,
        modifier = Modifier.semantics { heading() },
    )
}

/** 底部标签里的一个：图标、名称，右上角的点（没有的是空的）和它念什么。 */
internal class DockItem(val icon: Int, val name: String, val dot: Color? = null, val note: String = "")

/** 首页底部：浮着的标签，右边一个圆按钮（`add` 是空的时没有）。 */
@Composable
internal fun Dock(items: List<DockItem>, at: Int, onPick: (Int) -> Unit, add: (@Composable () -> Unit)?) {
    val p = kuai
    // 窄的手机上收一点，给右边的圆按钮留够地方
    val cell = ((LocalConfiguration.current.screenWidthDp - 124) / items.size.coerceAtLeast(4)).coerceIn(44, 60).dp
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Row(Modifier.glass(CircleShape).padding(5.dp), horizontalArrangement = Arrangement.spacedBy(2.dp)) {
            items.forEachIndexed { i, item ->
                val on = i == at
                Box(
                    Modifier
                        .selectable(on, remember { MutableInteractionSource() }, indication = null, role = Role.Tab) { onPick(i) }
                        .semantics { contentDescription = if (item.note.isEmpty()) item.name else item.name + " · " + item.note }
                        .size(cell, 46.dp)
                        .background(if (on) p.sel else Color.Transparent, CircleShape),
                    contentAlignment = Alignment.Center,
                ) {
                    Ico(item.icon, if (on) p.act else p.mute, 22.dp)
                    if (item.dot != null) Box(Modifier.align(Alignment.TopEnd).padding(top = 9.dp, end = 14.dp).size(8.dp).background(item.dot, CircleShape))
                }
            }
        }
        Spacer(Modifier.weight(1f))
        add?.invoke()
    }
}

/** 竖着叠放的底部控件，最上面写 `error`（出错，红的）、`note`（结果、原因）。 */
@Composable
internal fun FootColumn(note: String = "", error: String? = null, content: @Composable () -> Unit) {
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        val lines = listOf(error.orEmpty() to kuai.bad, note to kuai.mute).filter { it.first.isNotEmpty() }
        // 上面让出一截：滚过来的内容到文字这里已经看不见
        if (lines.isNotEmpty()) Column(Modifier.padding(start = 4.dp, end = 4.dp, top = FOOT_CLEAR), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            lines.forEach { (text, color) -> Text(text, color = color, fontSize = 14.5.sp, lineHeight = 21.sp) }
        }
        content()
    }
}
