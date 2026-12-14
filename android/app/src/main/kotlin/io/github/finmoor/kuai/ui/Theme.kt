package io.github.finmoor.kuai.ui

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color

/** 配色，照原型第三版（docs 的 design/android/design-demos/v3.css 两套 `.ph[data-th]`）。 */
@Immutable
data class Palette(
    val dark: Boolean,
    val bg: Color,
    val surf: Color,
    val raised: Color,
    val high: Color,
    val line: Color,
    val fg: Color,
    val mute: Color,
    val dim: Color,
    val press: Color,
    val sel: Color,
    val acc: Color,
    val accText: Color,
    val accFill: Color,
    val accHigh: Color,
    val onAcc: Color,
    val tonal: Color,
    val accGlow: Color,
    val red: Color,
    val green: Color,
    val wait: Color,
    val waitText: Color,
    val waitBg: Color,
    val waitLine: Color,
    /** 对比里加的、删的行，段头 */
    val addBg: Color,
    val addFg: Color,
    val delBg: Color,
    val delFg: Color,
    val hunkBg: Color,
    /** 终端的底色、亮字、暗字（确认卡里的命令也用） */
    val termBg: Color,
    val termBright: Color,
    val termDim: Color,
    val hues: List<Color>,
    val scrim: Color,
    /** 分段控件的底（首页的三个标签） */
    val track: Color,
)

val DarkPalette = Palette(
    dark = true,
    bg = Color(0xFF17181B),
    surf = Color(0xFF202226),
    raised = Color(0xFF272A2F),
    high = Color(0xFF30333A),
    line = Color(0xFF2C2F35),
    fg = Color(0xFFE0E3E8),
    mute = Color(0xFF9AA0AA),
    dim = Color(0xFF6C727C),
    press = Color(0xFF2A2D33),
    sel = Color(0xFF253961),
    acc = Color(0xFF3B7BF6),
    accText = Color(0xFF80ABFF),
    accFill = Color(0xFF2D69E6),
    accHigh = Color(0xFF4A88FB),
    onAcc = Color(0xFFF4F7FF),
    tonal = Color(0x2B3B7BF6),
    accGlow = Color(0x662D69E6),
    red = Color(0xFFF0635C),
    green = Color(0xFF58C26E),
    wait = Color(0xFFE2AA3E),
    waitText = Color(0xFFEFBF5F),
    waitBg = Color(0x24E2AA3E),
    waitLine = Color(0x66E2AA3E),
    addBg = Color(0xFF213326),
    addFg = Color(0xFFB9E3C0),
    delBg = Color(0xFF3A2426),
    delFg = Color(0xFFF0B8B8),
    hunkBg = Color(0xFF232C3A),
    termBg = Color(0xFF121315),
    termBright = Color(0xFFF2F3F5),
    termDim = Color(0xFF8E939C),
    hues = listOf(
        Color(0xFF5AA2F7), Color(0xFFB68AF2), Color(0xFF41BFC9),
        Color(0xFF5DB563), Color(0xFFE2834C), Color(0xFFD377A7),
    ),
    scrim = Color(0x99000000),
    track = Color(0xFF0F1012),
)

val LightPalette = Palette(
    dark = false,
    bg = Color(0xFFF1F2F5),
    surf = Color(0xFFFFFFFF),
    raised = Color(0xFFFFFFFF),
    high = Color(0xFFE9ECF1),
    line = Color(0xFFE7E9ED),
    fg = Color(0xFF1B1F25),
    mute = Color(0xFF5B6470),
    dim = Color(0xFF8B929C),
    press = Color(0xFFEDEFF3),
    sel = Color(0xFFDBE7FF),
    acc = Color(0xFF2563EB),
    accText = Color(0xFF1F55D6),
    accFill = Color(0xFF2360E6),
    accHigh = Color(0xFF3A78F6),
    onAcc = Color(0xFFFFFFFF),
    tonal = Color(0x1A2563EB),
    accGlow = Color(0x472563EB),
    red = Color(0xFFCF222E),
    green = Color(0xFF1A7F37),
    wait = Color(0xFFB07800),
    waitText = Color(0xFF8A5D00),
    waitBg = Color(0xFFFCF0CD),
    waitLine = Color(0xFFE6C36B),
    addBg = Color(0xFFE6FFEC),
    addFg = Color(0xFF116329),
    delBg = Color(0xFFFFEBE9),
    delFg = Color(0xFFA40E26),
    hunkBg = Color(0xFFDDF4FF),
    termBg = Color(0xFFFAFBFC),
    termBright = Color(0xFF1F2328),
    termDim = Color(0xFF6A6E7A),
    hues = listOf(
        Color(0xFF0969DA), Color(0xFF8250DF), Color(0xFF1B7C83),
        Color(0xFF1A7F37), Color(0xFFB54417), Color(0xFFA93987),
    ),
    scrim = Color(0x5C0F172A),
    track = Color(0xFFE3E6EB),
)

val LocalPalette = staticCompositionLocalOf { DarkPalette }

/** 当前的配色。 */
val kuai: Palette
    @Composable get() = LocalPalette.current

@Composable
fun KuaiTheme(dark: Boolean = isSystemInDarkTheme(), content: @Composable () -> Unit) {
    val p = if (dark) DarkPalette else LightPalette
    // 系统组件（弹层、波纹、输入框）用 Material 的配色，对上同一套颜色
    val scheme = if (dark) {
        darkColorScheme(
            primary = p.acc, onPrimary = p.onAcc, background = p.bg, onBackground = p.fg,
            surface = p.surf, onSurface = p.fg, surfaceContainerLow = p.raised,
            surfaceContainer = p.raised, surfaceContainerHigh = p.raised,
            onSurfaceVariant = p.mute, outline = p.line, outlineVariant = p.line, error = p.red,
            scrim = p.scrim,
        )
    } else {
        lightColorScheme(
            primary = p.acc, onPrimary = p.onAcc, background = p.bg, onBackground = p.fg,
            surface = p.surf, onSurface = p.fg, surfaceContainerLow = p.raised,
            surfaceContainer = p.raised, surfaceContainerHigh = p.raised,
            onSurfaceVariant = p.mute, outline = p.line, outlineVariant = p.line, error = p.red,
            scrim = p.scrim,
        )
    }
    CompositionLocalProvider(LocalPalette provides p) {
        MaterialTheme(colorScheme = scheme, content = content)
    }
}
