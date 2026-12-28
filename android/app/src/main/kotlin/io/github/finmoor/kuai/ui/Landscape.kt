package io.github.finmoor.kuai.ui

import android.app.Activity
import android.content.Context
import android.content.ContextWrapper
import android.content.res.Configuration
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat

/** 横屏。 */
@Composable
fun isLandscape(): Boolean = LocalConfiguration.current.orientation == Configuration.ORIENTATION_LANDSCAPE

/** 竖着拿的窄手机：顶栏的边距、图标收紧一些，地方留给标题（三个图标的会话页上标题只剩两个字）。 */
@Composable
fun narrow() = !isLandscape() && LocalConfiguration.current.screenWidthDp < 400

/** 横屏、输入法弹出着：顶栏收起，留给终端、对话。 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun headerHidden(): Boolean = isLandscape() && WindowInsets.isImeVisible

/** 横屏时列表两边各留的宽度：内容限宽 [CONTENT_MAX] 居中（加进 contentPadding，滑动仍是整个宽度）。 */
fun sideOf(width: Dp): Dp = ((width - CONTENT_MAX) / 2).coerceAtLeast(0.dp)

/** 终端页：横屏时不显示状态栏（从顶上往下滑临时显示）。 */
@Composable
fun HideStatusBar() {
    val landscape = isLandscape()
    val view = LocalView.current
    DisposableEffect(landscape) {
        val window = view.context.activity()?.window
        if (!landscape || window == null) return@DisposableEffect onDispose {}
        val bars = WindowCompat.getInsetsController(window, view)
        bars.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        bars.hide(WindowInsetsCompat.Type.statusBars())
        onDispose { bars.show(WindowInsetsCompat.Type.statusBars()) }
    }
}

internal tailrec fun Context.activity(): Activity? = when (this) {
    is Activity -> this
    is ContextWrapper -> baseContext.activity()
    else -> null
}
