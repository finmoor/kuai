package io.github.finmoor.kuai.ui

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.text.selection.LocalTextSelectionColors
import androidx.compose.foundation.text.selection.TextSelectionColors
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.unit.sp

/**
 * 配色：主色（紫）是选中的、能点的、主要的按钮、自己说的话；等待处理琥珀，失败、额度用完红，新回复蓝；其余灰阶。名字和
 * 数值同一张表：网页 `web/src/styles.css`、电脑版 `fr-ui` 的 `palette.rs`，三处一起改；终端默认的字色、底色在
 * `fr-mobile` 的 `term.rs`。
 */
@Immutable
data class Palette(
    val dark: Boolean,
    val bg: Color,
    /** 正文、次要、最弱的字。`dim` 不放在 `f2` 上：对比度不够 */
    val fg: Color,
    val mute: Color,
    val dim: Color,
    /** 圆角的面、输入框、药丸 */
    val field: Color,
    /** 空着的圈、点不了的按钮 */
    val f2: Color,
    /** 弹层 */
    val pop: Color,
    /** 看内容的面：代码、对比 */
    val code: Color,
    /** 主按钮、开关、勾、分段里选中的，和上面的字 */
    val pri: Color,
    val on: Color,
    /** 主色的字和图标；选中的底；自己说的话 */
    val act: Color,
    val sel: Color,
    val bub: Color,
    /** 正在输入的边 */
    val focus: Color,
    /** 新回复、等待处理、失败 */
    val new: Color,
    val wait: Color,
    val bad: Color,
    /** 等待处理的点和条，新回复的点：比字亮一档；要人答的卡片的底 */
    val wdot: Color,
    val ndot: Color,
    val wbg: Color,
    /** 两根筷子；第二根的颜色也是代码里的关键字 */
    val sa: Color,
    val sb: Color,
    /** 代码里的字符串、注释 */
    val str: Color,
    val cmt: Color,
    /** 线、按下、次要按钮的底：叠在哪一层上都看得出 */
    val line: Color,
    val hov: Color,
    val cur: Color,
    /** 边：输入框和药丸，面，要人答的卡片 */
    val hair: Color,
    val face: Color,
    val wface: Color,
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
    field = Color(0xFF232321),
    f2 = Color(0xFF3B3936),
    pop = Color(0xFF2E2D2A),
    code = Color(0xFF20201E),
    pri = Color(0xFF7C62DD),
    on = Color.White,
    act = Color(0xFFC6B8FC),
    sel = Color(165, 140, 255).copy(alpha = 0.20f),
    bub = Color(0xFF332C50),
    focus = Color(0xFF7C62DD),
    new = Color(0xFF6BA3F3),
    wait = Color(0xFFE6AD4D),
    bad = Color(0xFFF68E87),
    wdot = Color(0xFFE6AD4D),
    ndot = Color(0xFF6BA3F3),
    wbg = Color(0xFF382F21),
    sa = Color(0xFFECE3CF),
    sb = Color(0xFFCFA36B),
    str = Color(0xFFA9BF98),
    cmt = Color(0xFF9D9B93),
    line = Color(255, 250, 240).copy(alpha = 0.12f),
    hov = Color(255, 250, 240).copy(alpha = 0.075f),
    cur = Color(255, 250, 240).copy(alpha = 0.145f),
    hair = Color(255, 250, 240).copy(alpha = 0.15f),
    face = Color.Transparent,
    wface = Color(230, 173, 77).copy(alpha = 0.34f),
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
    field = Color.White,
    f2 = Color(0xFFDBD8D1),
    pop = Color.White,
    code = Color.White,
    pri = Color(0xFF6648D4),
    on = Color.White,
    act = Color(0xFF5535BD),
    sel = Color(116, 82, 255).copy(alpha = 0.18f),
    bub = Color(0xFFEBE5FD),
    focus = Color(0xFF6648D4).copy(alpha = 0.72f),
    new = Color(0xFF245BBD),
    wait = Color(0xFF845300),
    bad = Color(0xFFB52F27),
    wdot = Color(0xFFCF7F00),
    ndot = Color(0xFF1F7AE8),
    wbg = Color(0xFFFEF6E7),
    sa = Color(0xFFC9A36A),
    sb = Color(0xFF8A5A26),
    str = Color(0xFF4D6B36),
    cmt = Color(0xFF626059),
    line = Color(40, 34, 22).copy(alpha = 0.15f),
    hov = Color(40, 34, 22).copy(alpha = 0.065f),
    cur = Color(40, 34, 22).copy(alpha = 0.135f),
    hair = Color(40, 34, 22).copy(alpha = 0.17f),
    face = Color(40, 34, 22).copy(alpha = 0.13f),
    wface = Color(200, 125, 0).copy(alpha = 0.36f),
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

/** 弹层里选中的：深色的弹层比页面亮，淡一点 */
val Palette.selPop: Color get() = if (dark) sel.copy(alpha = 0.17f) else sel

/** 带一点主色的图标：导航、插件；文件；改动 */
val Palette.ico: Color get() = act.copy(alpha = 0.62f).compositeOver(mute)
val Palette.icof: Color get() = act.copy(alpha = 0.45f).compositeOver(mute)
val Palette.icom: Color get() = act.copy(alpha = 0.80f).compositeOver(mute)

/** 链接、能点的字下面的线 */
val Palette.ul: Color get() = act.copy(alpha = 0.40f)

/** 开关、进度条的槽 */
val Palette.rail: Color get() = fg.copy(alpha = 0.14f)

/** 搜到的字垫的底，现在停着的那一处和它的字 */
val Palette.findBack: Color get() = wdot.copy(alpha = 0.26f)
val Palette.findNow: Color get() = wdot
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
        surface = p.bg, onSurface = p.fg, surfaceContainerLow = p.pop,
        surfaceContainer = p.pop, surfaceContainerHigh = p.pop, surfaceContainerHighest = p.f2,
        onSurfaceVariant = p.mute, outline = p.dim, outlineVariant = p.line, error = p.bad,
        scrim = VEIL,
    )
    CompositionLocalProvider(LocalPalette provides p) {
        MaterialTheme(colorScheme = scheme, typography = TYPE) {
            CompositionLocalProvider(LocalTextSelectionColors provides TextSelectionColors(p.pri, p.pri.copy(alpha = 0.28f)), content = content)
        }
    }
}
