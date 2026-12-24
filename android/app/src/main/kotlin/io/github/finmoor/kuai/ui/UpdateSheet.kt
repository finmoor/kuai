package io.github.finmoor.kuai.ui

import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.Updater
import io.github.finmoor.kuai.Updater.Phase
import java.util.Locale

/** 小牌、设置里「检查更新」那一行要提示的新版本：跳过的版本没在下载、没下好时不提示。 */
private fun shown(release: Updater.Release?, phase: Phase, skipped: String?): Updater.Release? = when {
    release == null -> null
    phase is Phase.Idle || phase is Phase.NeedPermission -> release.takeIf { it.version != skipped }
    else -> release
}

/**
 * 首页顶栏齿轮左边的小牌（同电脑版标题栏）：新版本、正在下载、下好了（在 WLAN 下自动下的）、更新失败。已是最新、
 * 跳过了这一版时不显示。点击看更新说明。
 */
@Composable
fun UpdatePill(updater: Updater, onClick: () -> Unit) {
    val p = kuai
    val release by updater.release.collectAsState()
    val phase by updater.phase.collectAsState()
    val skipped by updater.skipped.collectAsState()
    val r = shown(release, phase, skipped) ?: return
    val now = phase
    val ready = now == Phase.Ready || now == Phase.Installing
    val failed = now is Phase.Failed
    val (icon, text) = when {
        now is Phase.Downloading -> R.drawable.ic_download to stringResource(R.string.update_downloading, percent(now))
        ready -> R.drawable.ic_circle_arrow_up to stringResource(R.string.update_install_now)
        failed -> R.drawable.ic_triangle_alert to stringResource(R.string.update_failed)
        else -> R.drawable.ic_circle_arrow_up to stringResource(R.string.update_new, r.version)
    }
    val color = when {
        ready -> p.onAcc
        failed -> p.red
        else -> p.accText
    }
    val fill = when {
        ready -> Brush.verticalGradient(listOf(p.accHigh, p.accFill))
        failed -> Brush.verticalGradient(listOf(p.red.copy(alpha = 0.14f), p.red.copy(alpha = 0.14f)))
        else -> Brush.verticalGradient(listOf(p.tonal, p.tonal))
    }
    Row(
        Modifier
            .padding(end = 2.dp)
            .height(36.dp)
            .clip(RoundedCornerShape(18.dp))
            .background(fill)
            .clickable(onClick = onClick)
            .padding(start = 10.dp, end = 13.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Ico(icon, color, size = 17.dp)
        Text(text, color = color, fontSize = 14.sp, fontWeight = FontWeight.SemiBold, maxLines = 1)
    }
}

private fun percent(phase: Phase.Downloading): Int =
    if (phase.total > 0) ((phase.done * 100) / phase.total).toInt().coerceIn(0, 100) else 0

/**
 * 更新说明（底部弹层）：安卓版的改动在前，电脑版和主机的折起来；「跳过此版本」「更新」（下好了的是「安装」）。
 * 下载中是进度和「取消」；失败了写原因，可重试。第一次更新先说明须在系统设置中允许安装应用，允许后回到 Kuai 即
 * 接着下载、安装（[Updater.foreground]）。
 */
@Composable
fun UpdateSheet(updater: Updater, onDismiss: () -> Unit) {
    val p = kuai
    val context = LocalContext.current
    val release by updater.release.collectAsState()
    val phase by updater.phase.collectAsState()
    val skipped by updater.skipped.collectAsState()
    var asking by remember { mutableStateOf(false) }
    // 下完交给系统安装时弹层就没用了；打开时已在安装的不关
    var was by remember { mutableStateOf(phase) }
    LaunchedEffect(phase) {
        if (phase == Phase.Installing && was != Phase.Installing) onDismiss()
        was = phase
    }
    val r = release
    if (r == null) {
        LaunchedEffect(Unit) { onDismiss() }
        return
    }
    val go: () -> Unit = {
        if (updater.canInstall()) {
            updater.update()
        } else {
            asking = true
        }
    }
    val skip = if (r.version == skipped) {
        null
    } else {
        stringResource(R.string.update_skip) to {
            updater.skip()
            onDismiss()
        }
    }
    Sheet(onDismiss) {
        val now = phase
        when {
            asking -> {
                Text(
                    stringResource(R.string.update_perm_title),
                    color = p.fg,
                    fontSize = 17.sp,
                    fontWeight = FontWeight.Bold,
                    modifier = Modifier.padding(start = 20.dp, end = 20.dp, top = 8.dp, bottom = 10.dp),
                )
                Text(
                    stringResource(R.string.update_perm_body),
                    color = p.mute,
                    fontSize = 14.5.sp,
                    lineHeight = 23.sp,
                    modifier = Modifier.padding(start = 20.dp, end = 20.dp, bottom = 8.dp),
                )
                Actions {
                    SheetButton(stringResource(R.string.cancel), Kind.PLAIN) { asking = false }
                    SheetButton(stringResource(R.string.update_perm_go), Kind.PRIMARY) {
                        updater.allowInstalls(context)
                        onDismiss()
                    }
                }
            }
            now is Phase.Downloading -> {
                Head(R.drawable.ic_download, null, stringResource(R.string.update_downloading_version, r.version), "github.com")
                Progress(now.done, now.total)
                Actions { SheetButton(stringResource(R.string.cancel), Kind.PLAIN) { updater.cancel() } }
            }
            now is Phase.Failed -> {
                Head(R.drawable.ic_triangle_alert, p.red, stringResource(R.string.update_failed), now.reason)
                Actions {
                    if (skip != null) SheetButton(skip.first, Kind.GHOST, onClick = skip.second)
                    SheetButton(stringResource(R.string.update_retry), Kind.PRIMARY, onClick = go)
                }
            }
            else -> {
                val ready = now == Phase.Ready || now == Phase.Installing
                val meta = if (ready) {
                    stringResource(R.string.update_verified)
                } else {
                    listOfNotNull(
                        stringResource(R.string.update_current, updater.current),
                        megabytes(r.size).takeIf { r.size > 0 },
                        if (skip == null) stringResource(R.string.update_skipped_mark) else null,
                    ).joinToString(" · ")
                }
                Head(
                    if (ready) R.drawable.ic_shield_check else R.drawable.ic_circle_arrow_up,
                    if (ready) p.green else null,
                    "Kuai ${r.version}",
                    meta,
                )
                Column(Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState())) {
                    Notes(r) { openUrl(context, r.page) }
                }
                Actions {
                    if (skip != null) SheetButton(skip.first, Kind.GHOST, onClick = skip.second)
                    SheetButton(
                        stringResource(if (ready) R.string.update_install else R.string.update_now),
                        Kind.PRIMARY,
                        busy = now == Phase.Installing,
                        onClick = go,
                    )
                }
            }
        }
    }
}

/** 用浏览器打开网页（邮箱地址用邮件 App）。别的地址不开：说明、文档、插件里写什么都有可能。 */
internal fun openUrl(context: Context, url: String) {
    val uri = Uri.parse(url).normalizeScheme()
    if (uri.scheme !in setOf("http", "https", "mailto")) return
    try {
        context.startActivity(Intent(Intent.ACTION_VIEW, uri))
    } catch (_: RuntimeException) {
        // 没有浏览器、系统不让开：不处理
    }
}

/** 弹层顶上：图标（[tint] 是它的颜色，空的用主色）、标题、一行小字。 */
@Composable
private fun Head(icon: Int, tint: Color?, title: String, meta: String) {
    val p = kuai
    Row(
        Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, top = 8.dp, bottom = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Box(
            Modifier
                .size(44.dp)
                .clip(RoundedCornerShape(14.dp))
                .background(tint?.copy(alpha = 0.14f) ?: p.tonal),
            contentAlignment = Alignment.Center,
        ) {
            Ico(icon, tint ?: p.accText, size = 22.dp)
        }
        Column(Modifier.weight(1f)) {
            Text(title, color = p.fg, fontSize = 18.sp, fontWeight = FontWeight.SemiBold)
            if (meta.isNotEmpty()) Text(meta, color = p.mute, fontSize = 13.5.sp, modifier = Modifier.padding(top = 1.dp))
        }
    }
}

/** 更新说明：安卓版的改动；电脑版和主机的折着（没有安卓版的改动时展开）；完整的在发布页上。 */
@Composable
private fun Notes(release: Updater.Release, onPage: () -> Unit) {
    val p = kuai
    var more by remember(release.version) { mutableStateOf(release.phone.isEmpty()) }
    if (release.phone.isNotEmpty()) {
        Text(
            stringResource(R.string.update_phone),
            color = p.mute,
            fontSize = 13.sp,
            fontWeight = FontWeight.SemiBold,
            modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 12.dp, bottom = 6.dp),
        )
        Bullets(release.phone)
    }
    if (release.other.isNotEmpty()) {
        Row(
            Modifier
                .fillMaxWidth()
                .clickable { more = !more }
                .padding(start = 16.dp, end = 16.dp, top = 12.dp, bottom = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Text(
                stringResource(R.string.update_others, release.other.size),
                color = p.mute,
                fontSize = 13.sp,
                fontWeight = FontWeight.SemiBold,
            )
            Ico(if (more) R.drawable.ic_chevron_up else R.drawable.ic_chevron_down, p.mute, size = 16.dp)
        }
        if (more) Bullets(release.other)
    }
    Row(
        Modifier
            .padding(start = 10.dp, top = 4.dp)
            .clip(RoundedCornerShape(8.dp))
            .clickable(onClick = onPage)
            .padding(horizontal = 6.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Text(stringResource(R.string.update_full_notes), color = p.accText, fontSize = 14.sp)
        Ico(R.drawable.ic_external_link, p.accText, size = 15.dp)
    }
}

@Composable
private fun Bullets(lines: List<String>) {
    val p = kuai
    Column(Modifier.padding(start = 20.dp, end = 16.dp), verticalArrangement = Arrangement.spacedBy(7.dp)) {
        lines.forEach { line ->
            Row {
                // 对齐第一行文字的中线（行高 23）
                Box(
                    Modifier
                        .padding(top = 9.dp)
                        .size(5.dp)
                        .background(p.accText, CircleShape),
                )
                Spacer(Modifier.size(9.dp))
                Text(line, color = p.fg, fontSize = 14.5.sp, lineHeight = 23.sp)
            }
        }
    }
}

private enum class Kind { GHOST, PLAIN, PRIMARY }

/** 弹层底下一排按钮，平分一行。 */
@Composable
private fun Actions(content: @Composable RowScope.() -> Unit) {
    Row(
        Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, top = 12.dp, bottom = 2.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        content = content,
    )
}

@Composable
private fun RowScope.SheetButton(text: String, kind: Kind, busy: Boolean = false, onClick: () -> Unit) {
    val p = kuai
    val shape = RoundedCornerShape(14.dp)
    Box(
        Modifier
            .weight(1f)
            .height(46.dp)
            .then(if (kind == Kind.PRIMARY) Modifier.shadow(6.dp, shape, ambientColor = p.accGlow, spotColor = p.accGlow) else Modifier)
            .clip(shape)
            .background(
                when (kind) {
                    Kind.PRIMARY -> Brush.verticalGradient(listOf(p.accHigh, p.accFill))
                    Kind.PLAIN -> Brush.verticalGradient(listOf(p.high, p.high))
                    Kind.GHOST -> Brush.verticalGradient(listOf(Color.Transparent, Color.Transparent))
                },
            )
            .clickable(enabled = !busy, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        if (busy) {
            Spinner(18.dp)
        } else {
            Text(
                text,
                color = when (kind) {
                    Kind.PRIMARY -> p.onAcc
                    Kind.PLAIN -> p.fg
                    Kind.GHOST -> p.mute
                },
                fontSize = 15.sp,
                fontWeight = if (kind == Kind.GHOST) FontWeight.Medium else FontWeight.SemiBold,
                maxLines = 1,
            )
        }
    }
}

@Composable
private fun Progress(done: Long, total: Long) {
    val p = kuai
    val fraction = if (total > 0) (done.toFloat() / total).coerceIn(0f, 1f) else 0f
    // 进度来得密：用弹簧接着当前速度走，缓动每次从头起步会越落越远
    val shown by animateFloatAsState(fraction, spring(stiffness = Spring.StiffnessMediumLow), label = "progress")
    Box(
        Modifier
            .padding(start = 16.dp, end = 16.dp, top = 10.dp, bottom = 8.dp)
            .fillMaxWidth()
            .height(6.dp)
            .clip(CircleShape)
            .background(p.high),
    ) {
        Box(
            Modifier
                .fillMaxWidth(shown)
                .fillMaxHeight()
                .clip(CircleShape)
                .background(Brush.horizontalGradient(listOf(p.accFill, p.accHigh))),
        )
    }
    Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp)) {
        Text("${megabytes(done)} / ${megabytes(total)}", color = p.mute, fontSize = 13.sp, modifier = Modifier.weight(1f))
        Text("${(fraction * 100).toInt()}%", color = p.mute, fontSize = 13.sp)
    }
}

/**
 * 设置 → 更新 第一行「检查更新」：右边是状态（正在检查、有新版本、正在下载、已下载、更新失败、已是最新）。有新版本时
 * 点击看更新说明，否则检查一次。
 */
@Composable
fun UpdateCheckRow(updater: Updater, onRelease: () -> Unit) {
    val p = kuai
    val check by updater.check.collectAsState()
    val release by updater.release.collectAsState()
    val phase by updater.phase.collectAsState()
    val skipped by updater.skipped.collectAsState()
    val r = release
    val now = phase
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 54.dp)
            .clickable { if (r != null) onRelease() else updater.check() }
            .padding(start = 16.dp, end = 12.dp, top = 10.dp, bottom = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        val failed = (check as? Updater.Check.Failed)?.takeIf { r == null }
        Column(Modifier.weight(1f)) {
            Text(stringResource(R.string.update_check), color = p.fg, fontSize = 15.5.sp)
            if (failed != null) Text(failed.reason, color = p.mute, fontSize = 12.5.sp, modifier = Modifier.padding(top = 2.dp))
        }
        val c = check
        when {
            c is Updater.Check.Running && r == null -> {
                Spinner(14.dp)
                Text(stringResource(R.string.update_checking), color = p.mute, fontSize = 14.5.sp)
            }
            r != null -> {
                val (text, color) = when {
                    now is Phase.Downloading -> stringResource(R.string.update_downloading, percent(now)) to p.mute
                    now == Phase.Ready || now == Phase.Installing -> stringResource(R.string.update_downloaded, r.version) to p.accText
                    now is Phase.Failed -> stringResource(R.string.update_failed) to p.red
                    else -> listOfNotNull(
                        stringResource(R.string.update_new, r.version),
                        if (r.version == skipped) stringResource(R.string.update_skipped_mark) else null,
                    ).joinToString(" · ") to p.accText
                }
                Text(text, color = color, fontSize = 14.5.sp, maxLines = 1)
                Ico(R.drawable.ic_chevron_right, p.mute, size = 18.dp)
            }
            failed != null -> Text(stringResource(R.string.update_check_failed), color = p.red, fontSize = 14.5.sp)
            c is Updater.Check.Done -> Text(
                stringResource(R.string.update_latest_at, whenText((c.at / 1000).toULong())),
                color = p.mute,
                fontSize = 14.5.sp,
                maxLines = 1,
            )
        }
    }
}

/** 字节数写成 MB，一位小数。 */
private fun megabytes(bytes: Long): String = String.format(Locale.ROOT, "%.1f MB", bytes.coerceAtLeast(0) / 1048576.0)
