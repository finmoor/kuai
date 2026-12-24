package io.github.finmoor.kuai.ui

import androidx.annotation.DrawableRes
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.wrapContentWidth
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.scale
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
import io.github.finmoor.kuai.front.RowState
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

/** 程序表里有标志的程序（按 id）；别的画 AI 程序。 */
private val logos = mapOf(
    "claude" to R.drawable.logo_claude,
    "codex" to R.drawable.logo_codex,
    "opencode" to R.drawable.logo_opencode,
    "agy" to R.drawable.logo_agy,
    "qwen" to R.drawable.logo_qwen,
    "kimi" to R.drawable.logo_kimi,
    "copilot" to R.drawable.logo_copilot,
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

/** 程序的线条图标画小一点，和填充的标志看着一样大。 */
private fun Tool.lined() = toolIcon(this).let { it == R.drawable.ic_sparkles || it == R.drawable.ic_play || it == R.drawable.ic_terminal }

/**
 * 会话前面的程序图标：形状认程序，颜色表示状态（待查看黄、运行中蓝，休眠的淡一半）。跑着 AI 程序的
 * 终端会话在角上加终端标记，和对话会话分开。`icon`：不画程序的图标，画这个。
 */
@Composable
fun ToolTile(
    tool: Tool,
    state: RowState?,
    terminal: Boolean,
    size: Dp = 40.dp,
    radius: Dp = 12.dp,
    icon: (@Composable (Color) -> Unit)? = null,
) {
    val p = kuai
    val (fg, bg, edge) = when (state) {
        RowState.WAITING -> Triple(p.wait, p.waitBg, p.waitLine)
        RowState.FAILED -> Triple(p.red, p.red.copy(alpha = 0.12f), Color.Transparent)
        RowState.RUNNING, RowState.WAKING -> Triple(p.accText, p.tonal, Color.Transparent)
        else -> Triple(p.mute, p.high, Color.Transparent)
    }
    val shape = RoundedCornerShape(radius)
    Box(Modifier.size(size)) {
        Box(
            Modifier.size(size).background(bg, shape).border(1.dp, edge, shape),
            contentAlignment = Alignment.Center,
        ) {
            if (icon != null) {
                icon(fg)
            } else {
                Ico(
                    toolIcon(tool),
                    fg,
                    size = if (tool.lined()) size * 0.5f else size * 0.45f,
                    modifier = Modifier.alpha(if (state == RowState.ASLEEP) 0.5f else 1f),
                )
            }
        }
        if (terminal && !tool.lined()) {
            // 小图标（一行的列表）配小一号的终端角标
            val small = size < 36.dp
            val badge = RoundedCornerShape(if (small) 6.dp else 7.dp)
            Box(
                Modifier
                    .align(Alignment.BottomEnd)
                    .offset(if (small) 3.dp else 4.dp, if (small) 3.dp else 4.dp)
                    .size(if (small) 16.dp else 20.dp)
                    .background(p.raised, badge)
                    .border(2.dp, p.surf, badge),
                contentAlignment = Alignment.Center,
            ) {
                Ico(R.drawable.ic_terminal, p.fg, size = if (small) 8.dp else 10.dp)
            }
        }
    }
}

/** 运行中前面那个呼吸的点。 */
@Composable
fun Pulse(color: Color) {
    val t = rememberInfiniteTransition(label = "pulse")
    val k by t.animateFloat(1f, 0.3f, infiniteRepeatable(tween(800), RepeatMode.Reverse), label = "k")
    Box(Modifier.size(6.dp).scale(0.75f + 0.25f * k).alpha(k).background(color, CircleShape))
}

@Composable
fun Spinner(size: Dp = 16.dp, color: Color = kuai.accText) {
    CircularProgressIndicator(
        modifier = Modifier.size(size),
        color = color,
        trackColor = kuai.line,
        strokeWidth = 2.dp,
    )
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
        content()
    }
}

/** 核心报的错写给人看的那句（`CoreException` 的 message 带着字段名）。 */
fun Throwable.reason(): String = (this as? CoreException.Failed)?.reason ?: message ?: toString()
