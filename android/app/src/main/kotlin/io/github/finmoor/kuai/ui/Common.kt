package io.github.finmoor.kuai.ui

import androidx.annotation.DrawableRes
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.wrapContentWidth
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.ColorMatrix
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.graphics.vector.PathParser
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.DialogWindowProvider
import androidx.core.view.WindowCompat
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.CoreException
import io.github.finmoor.kuai.core.toolColor
import io.github.finmoor.kuai.core.toolLogo
import io.github.finmoor.kuai.front.Mark
import io.github.finmoor.kuai.front.Tool
import kotlin.math.pow

/** 线条图标（Lucide，见 tools/make-android-icons.py）。 */
@Composable
fun Ico(@DrawableRes id: Int, tint: Color, size: Dp = 24.dp, modifier: Modifier = Modifier) {
    Icon(painterResource(id), contentDescription = null, tint = tint, modifier = modifier.size(size))
}

/** 程序的图标，哪里都用它画：官方配色；[color] 是给预设挑过的，照挑的填单色。[faint]：没给用的、休眠的、选不了的，去色变淡。 */
@Composable
internal fun ToolIco(tool: Tool, size: Dp, faint: Boolean = false, color: Color? = null) {
    val art = if (color == null && tool is Tool.Program) arts[tool.id] else null
    if (art != null) {
        val soft = if (faint) ColorFilter.colorMatrix(ColorMatrix().apply { setToSaturation(0f) }) else null
        return Image(painterResource(art), contentDescription = null, Modifier.size(size), alpha = if (faint) FAINT else 1f, colorFilter = soft)
    }
    val own = color ?: toolTint(tool)
    val tint = if (faint) own.luminance().let { gray -> Color(gray.pow(1 / 2.2f), gray.pow(1 / 2.2f), gray.pow(1 / 2.2f), FAINT) } else own
    val svg = remember(tool) { toolLogo(tool) }
    if (svg != null) PluginIcon(svg, "agent", tint, size) else Ico(toolIcon(tool), tint, size)
}

private const val FAINT = 0.5f

@DrawableRes
private fun toolIcon(tool: Tool): Int = when (tool) {
    is Tool.Program -> logos[tool.id] ?: R.drawable.ic_sparkles
    Tool.Agent -> R.drawable.ic_sparkles
    Tool.Command -> R.drawable.ic_play
    Tool.Shell -> R.drawable.ic_terminal
}

/** 程序的颜色：各家用自己的（程序表里的），标志是黑白的用文字的颜色，别的是次要文字的灰。画图标用 [ToolIco]。 */
@Composable
internal fun toolTint(tool: Tool): Color {
    val own = remember(tool) { toolColor(tool) }
    return when {
        own != null -> Color(0xFF000000 or own.toLong())
        tool is Tool.Program && (tool.id in logos || remember(tool) { toolLogo(tool) } != null) -> kuai.fg
        else -> kuai.mute
    }
}

/** 给预设挑的颜色（核心的 `icon_color`：`hue<n>`）；没挑过的是空的。数值同网页 `styles.css` 的 `--hue<n>`。 */
@Composable
internal fun pickedHue(color: String): Color? = color.removePrefix("hue").toIntOrNull()?.let { (if (kuai.dark) HUES else LIGHT_HUES).getOrNull(it) }

private val HUES = listOf(0xFF6BA3F3, 0xFFC3A3D6, 0xFF8ABCC0, 0xFF8FC18A, 0xFFEB915C, 0xFFDA8CA1).map { Color(it) }
private val LIGHT_HUES = listOf(0xFF245BBD, 0xFF7A4E96, 0xFF2F6F76, 0xFF286A35, 0xFFA84716, 0xFF9D4161).map { Color(it) }

/** 程序表里有标志的程序（按 id）；别的画 AI 程序。 */
private val logos = mapOf(
    "claude" to R.drawable.logo_claude,
    "codex" to R.drawable.logo_codex,
    "opencode" to R.drawable.logo_opencode,
    "agy" to R.drawable.logo_agy,
    "pi" to R.drawable.logo_pi,
)

/** 官方彩色的标志，见 tools/make-android-icons.py。 */
private val arts = mapOf("codex" to R.drawable.logo_codex_art, "agy" to R.drawable.logo_agy_art)

/** MCP 服务、技能前面的方块：标志或首字母，底色是同一种颜色淡淡地铺；黑白的跟文字。[round]：圆角。 */
@Composable
internal fun MarkTile(mark: Mark, size: Dp = 30.dp, round: Dp = 9.dp) {
    val p = kuai
    val own = (if (p.dark) mark.dark else mark.light).removePrefix("#").toLongOrNull(16)?.let { Color(0xFF000000 or it) }
    val color = own ?: p.fg
    val path = remember(mark.path) { if (mark.path.isEmpty()) null else PathParser().parsePathString(mark.path).toPath() }
    val ground = own?.copy(alpha = if (p.dark) 0.17f else 0.14f) ?: p.cur
    Box(Modifier.size(size).background(ground, RoundedCornerShape(round)), contentAlignment = Alignment.Center) {
        if (path != null) {
            Canvas(Modifier.size(size * 0.55f)) { scale(this.size.width / 24, Offset.Zero) { drawPath(path, color) } }
        } else {
            // 方块不跟着系统字号变大，字也不变
            val text = with(LocalDensity.current) { (size * 0.47f).toSp() }
            Text(mark.letter, color = color, fontSize = text, lineHeight = text * 1.3f, fontWeight = FontWeight.SemiBold, maxLines = 1)
        }
    }
}

/** 权限模式的图标（同电脑版）。 */
@DrawableRes
fun modeIcon(id: String): Int = when (id) {
    "supervised" -> R.drawable.ic_lock
    "edits" -> R.drawable.ic_pen
    "plan" -> R.drawable.ic_list
    "full" -> R.drawable.ic_shield_alert
    else -> R.drawable.ic_shield
}

/** 内容最宽多少：横屏、平板上列表、设置、对话限宽居中，不拉满整行。 */
val CONTENT_MAX = 620.dp

/** 内容限宽居中（[CONTENT_MAX]）：竖屏的手机放不满，照旧占满。 */
fun Modifier.wide(): Modifier = fillMaxWidth().wrapContentWidth(Alignment.CenterHorizontally).widthIn(max = CONTENT_MAX)

/** 叠在现在这页上的一整页：返回后下面的照旧。 */
@Composable
internal fun FullPage(onDismiss: () -> Unit, content: @Composable () -> Unit) {
    Dialog(onDismiss, DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
        // 弹层是单独的窗口，状态栏图标的深浅不跟着主界面，自己定
        val view = LocalView.current
        val dark = kuai.dark
        LaunchedEffect(view, dark) {
            val window = (view.parent as? DialogWindowProvider)?.window ?: return@LaunchedEffect
            WindowCompat.getInsetsController(window, view).isAppearanceLightStatusBars = !dark
        }
        // 从弹层里打开的也是一整页，不是弹层的底色
        CompositionLocalProvider(LocalRaised provides false, content = content)
    }
}

/** 核心报的错写给人看的那句（`CoreException` 的 message 带着字段名）。 */
fun Throwable.reason(): String = (this as? CoreException.Failed)?.reason ?: message ?: toString()
