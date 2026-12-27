package io.github.finmoor.kuai.ui

import androidx.annotation.DrawableRes
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.wrapContentWidth
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.painterResource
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
import io.github.finmoor.kuai.front.Tool

/** 线条图标（Lucide，见 tools/make-android-icons.py）。 */
@Composable
fun Ico(@DrawableRes id: Int, tint: Color, size: Dp = 24.dp, modifier: Modifier = Modifier) {
    Icon(painterResource(id), contentDescription = null, tint = tint, modifier = modifier.size(size))
}

@DrawableRes
fun toolIcon(tool: Tool): Int = when (tool) {
    is Tool.Program -> logos[tool.id] ?: R.drawable.ic_sparkles
    Tool.Agent -> R.drawable.ic_sparkles
    Tool.Command -> R.drawable.ic_play
    Tool.Shell -> R.drawable.ic_terminal
}

/** 程序图标的颜色：各家用自己的（程序表里的），标志是黑白的用文字的颜色，别的是次要文字的灰。 */
@Composable
internal fun toolTint(tool: Tool): Color {
    val own = remember(tool) { toolColor(tool) }
    return when {
        own != null -> Color(0xFF000000 or own.toLong())
        tool is Tool.Program && (tool.id in logos || toolSvg(tool) != null) -> kuai.fg
        else -> kuai.mute
    }
}

/** 程序的图标。`faint`：现在选不了的，淡一些。 */
@Composable
internal fun ToolIco(tool: Tool, size: Dp, faint: Boolean = false) {
    val own = toolTint(tool)
    val tint = if (faint) own.copy(alpha = 0.45f) else own
    val svg = toolSvg(tool)
    if (svg != null) PluginIcon(svg, "agent", tint, size) else Ico(toolIcon(tool), tint, size)
}

/** 插件带来的程序的标志；自己有图的是空的。 */
@Composable
private fun toolSvg(tool: Tool): String? = remember(tool) { toolLogo(tool) }

/** 程序表里有标志的程序（按 id）；别的画 AI 程序。 */
private val logos = mapOf(
    "claude" to R.drawable.logo_claude,
    "codex" to R.drawable.logo_codex,
    "opencode" to R.drawable.logo_opencode,
    "agy" to R.drawable.logo_agy,
    "pi" to R.drawable.logo_pi,
)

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
