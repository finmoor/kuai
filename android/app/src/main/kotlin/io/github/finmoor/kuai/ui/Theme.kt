package io.github.finmoor.kuai.ui

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.sp

/**
 * 配色：中性灰，有颜色的只有等待处理、失败、新回复。名字和数值同一张表：网页 `web/src/styles.css`、电脑版 `fr-ui` 的
 * `palette.rs`，三处一起改；终端默认的字色、底色在 `fr-mobile` 的 `term.rs`。
 */
@Immutable
data class Palette(
    val dark: Boolean,
    val bg: Color,
    /** 正文、次要、最弱的字。`dim` 不放在 `f2` 上：对比度不够 */
    val fg: Color,
    val mute: Color,
    val dim: Color,
    /** 圆角的面、输入框、弹层，和比它高一档的 */
    val f1: Color,
    val f2: Color,
    /** 浮在页面上的小菜单 */
    val pop: Color,
    /** 代码块 */
    val code: Color,
    /** 圆的图标按钮、开关、勾，和它上面的图标 */
    val pri: Color,
    val on: Color,
    /** 长条的主按钮和上面的字 */
    val pw: Color,
    val pwo: Color,
    /** 新回复、等待处理、失败 */
    val new: Color,
    val wait: Color,
    val bad: Color,
    /** 两根筷子；第二根的颜色也是代码里的关键字 */
    val sa: Color,
    val sb: Color,
    /** 代码里的字符串、注释 */
    val str: Color,
    val cmt: Color,
    /** 线、悬停、选中：叠在哪一层上都看得出 */
    val line: Color,
    val hov: Color,
    val cur: Color,
    /** 加的、删的行：底色，逐字的部分，字 */
    val add: Color,
    val del: Color,
    val add2: Color,
    val del2: Color,
    val ga: Color,
    val gd: Color,
    /** 浮着的控件：底色，描边从亮到暗的三段，影子 */
    val gl: Color,
    val e1: Color,
    val e2: Color,
    val e3: Color,
    val sh: Color,
    /** 主机占用：各项各有各的颜色（同电脑版 `marks::Part`） */
    val cpu: Color,
    val mem: Color,
    val disk: Color,
    val gpu: Color,
)

val DarkPalette = Palette(
    dark = true,
    bg = Color(0xFF171716),
    fg = Color(0xFFECEBE7),
    mute = Color(0xFFB0AEA7),
    dim = Color(0xFF9D9B93),
    f1 = Color(0xFF292826),
    f2 = Color(0xFF3B3936),
    pop = Color(0xFF2E2D2A),
    code = Color(0xFF20201E),
    pri = Color(0xFFE9E6DE),
    on = Color(0xFF1A1917),
    pw = Color(0xFF716D65),
    pwo = Color(0xFFFBF9F4),
    new = Color(0xFF6BA3F3),
    wait = Color(0xFFE6AD4D),
    bad = Color(0xFFF0746B),
    sa = Color(0xFFECE3CF),
    sb = Color(0xFFCFA36B),
    str = Color(0xFFA9BF98),
    cmt = Color(0xFF9D9B93),
    line = Color(255, 250, 240).copy(alpha = 0.12f),
    hov = Color(255, 250, 240).copy(alpha = 0.075f),
    cur = Color(255, 250, 240).copy(alpha = 0.145f),
    add = Color(126, 190, 120).copy(alpha = 0.11f),
    del = Color(240, 116, 107).copy(alpha = 0.11f),
    add2 = Color(126, 190, 120).copy(alpha = 0.27f),
    del2 = Color(240, 116, 107).copy(alpha = 0.28f),
    ga = Color(0xFF8FC18A),
    gd = Color(0xFFEE8D85),
    gl = Color(58, 57, 54).copy(alpha = 0.62f),
    e1 = Color.White.copy(alpha = 0.30f),
    e2 = Color.White.copy(alpha = 0.06f),
    e3 = Color.White.copy(alpha = 0.18f),
    sh = Color.Black.copy(alpha = 0.34f),
    cpu = Color(0xFF6BA3F3),
    mem = Color(0xFFC3A3D6),
    disk = Color(0xFF8ABCC0),
    gpu = Color(0xFF8FC18A),
)

val LightPalette = Palette(
    dark = false,
    bg = Color(0xFFFBFAF8),
    fg = Color(0xFF1C1B19),
    mute = Color(0xFF54524C),
    dim = Color(0xFF626059),
    f1 = Color(0xFFEBE9E4),
    f2 = Color(0xFFDBD8D1),
    pop = Color(0xFFFFFFFF),
    code = Color(0xFFF0EEEA),
    pri = Color(0xFF1E1D1B),
    on = Color(0xFFFBFAF8),
    pw = Color(0xFF1E1D1B),
    pwo = Color(0xFFFBFAF8),
    new = Color(0xFF245BBD),
    wait = Color(0xFF845300),
    bad = Color(0xFFB52F27),
    sa = Color(0xFFC9A36A),
    sb = Color(0xFF8A5A26),
    str = Color(0xFF4D6B36),
    cmt = Color(0xFF626059),
    line = Color(40, 34, 22).copy(alpha = 0.15f),
    hov = Color(40, 34, 22).copy(alpha = 0.065f),
    cur = Color(40, 34, 22).copy(alpha = 0.135f),
    add = Color(40, 130, 60).copy(alpha = 0.09f),
    del = Color(200, 50, 40).copy(alpha = 0.08f),
    add2 = Color(40, 130, 60).copy(alpha = 0.22f),
    del2 = Color(200, 50, 40).copy(alpha = 0.20f),
    ga = Color(0xFF286A35),
    gd = Color(0xFFAB332B),
    gl = Color.White.copy(alpha = 0.72f),
    e1 = Color.White.copy(alpha = 0.95f),
    e2 = Color(30, 28, 24).copy(alpha = 0.10f),
    e3 = Color(30, 28, 24).copy(alpha = 0.14f),
    sh = Color(40, 34, 22).copy(alpha = 0.12f),
    cpu = Color(0xFF245BBD),
    mem = Color(0xFF7A4E96),
    disk = Color(0xFF2F6F76),
    gpu = Color(0xFF286A35),
)

/** 搜到的字垫的底，现在停着的那一处和它的字 */
val Palette.findBack: Color get() = wait.copy(alpha = 0.34f)
val Palette.findNow: Color get() = if (dark) wait else Color(0xFFE6AD4D)
val FIND_INK = Color(0xFF1A1408)

/** 弹层下面压暗的一层，深浅一样 */
val VEIL = Color.Black.copy(alpha = 0.46f)

val LocalPalette = staticCompositionLocalOf { DarkPalette }

/** 当前的配色。 */
val kuai: Palette
    @Composable get() = LocalPalette.current

/** 没写字号的字：17、行高 24，不加字距（Material 默认的加）。 */
private val TYPE = Typography().let { it.copy(bodyLarge = it.bodyLarge.copy(fontSize = 17.sp, lineHeight = 24.sp, letterSpacing = 0.sp)) }

@Composable
fun KuaiTheme(dark: Boolean = isSystemInDarkTheme(), content: @Composable () -> Unit) {
    val p = if (dark) DarkPalette else LightPalette
    // 系统组件（弹层、波纹、选中文字）用 Material 的配色，对上同一套颜色
    val base = if (dark) darkColorScheme() else lightColorScheme()
    val scheme = base.copy(
        primary = p.pri, onPrimary = p.on, background = p.bg, onBackground = p.fg,
        surface = p.bg, onSurface = p.fg, surfaceContainerLow = p.f1,
        surfaceContainer = p.f1, surfaceContainerHigh = p.f1, surfaceContainerHighest = p.f2,
        onSurfaceVariant = p.mute, outline = p.dim, outlineVariant = p.line, error = p.bad,
        scrim = VEIL,
    )
    CompositionLocalProvider(LocalPalette provides p) {
        MaterialTheme(colorScheme = scheme, typography = TYPE, content = content)
    }
}
