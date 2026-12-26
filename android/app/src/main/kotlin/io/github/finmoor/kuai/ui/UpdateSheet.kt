package io.github.finmoor.kuai.ui

import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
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
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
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

/** 首页最上面的一行：有新版本、正在下载、下好了、更新失败；点了看更新说明。 */
@Composable
internal fun UpdateLine(updater: Updater, onClick: () -> Unit) {
    val p = kuai
    val release by updater.release.collectAsState()
    val phase by updater.phase.collectAsState()
    val skipped by updater.skipped.collectAsState()
    val r = shown(release, phase, skipped) ?: return
    val now = phase
    val failed = now is Phase.Failed
    val (icon, text) = when {
        now is Phase.Downloading -> R.drawable.ic_download to stringResource(R.string.update_downloading, percent(now))
        now == Phase.Ready || now == Phase.Installing -> R.drawable.ic_circle_arrow_up to stringResource(R.string.update_downloaded, r.version)
        failed -> R.drawable.ic_triangle_alert to stringResource(R.string.update_failed)
        else -> R.drawable.ic_circle_arrow_up to stringResource(R.string.update_new, r.version)
    }
    RowItem(text, Modifier.wide(), lead = { Ico(icon, if (failed) p.bad else p.mute, 20.dp) }, onClick = onClick) {
        if (now == Phase.Ready || now == Phase.Installing) Tail(stringResource(R.string.update_install_now), p.fg)
        Ico(R.drawable.ic_chevron_right, p.dim, 16.dp)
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
                Head(stringResource(R.string.update_perm_title), "")
                SheetText(stringResource(R.string.update_perm_body))
                Btns {
                    Btn(stringResource(R.string.cancel), Modifier.weight(1f)) { asking = false }
                    Btn(stringResource(R.string.update_perm_go), Modifier.weight(1f), Kind.MAIN) {
                        updater.allowInstalls(context)
                        onDismiss()
                    }
                }
            }
            now is Phase.Downloading -> {
                Head(stringResource(R.string.update_downloading_version, r.version), "github.com")
                Progress(now.done, now.total)
                Btns { Btn(stringResource(R.string.cancel), Modifier.weight(1f)) { updater.cancel() } }
            }
            now is Phase.Failed -> {
                Head(stringResource(R.string.update_failed), now.reason, bad = true)
                Btns {
                    if (skip != null) Btn(skip.first, Modifier.weight(1f), onClick = skip.second)
                    Btn(stringResource(R.string.update_retry), Modifier.weight(1f), Kind.MAIN, onClick = go)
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
                Head("Kuai ${r.version}", meta)
                Column(Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState())) {
                    Notes(r) { openUrl(context, r.page) }
                }
                Btns {
                    if (skip != null) Btn(skip.first, Modifier.weight(1f), onClick = skip.second)
                    Btn(
                        stringResource(if (ready) R.string.update_install else R.string.update_now),
                        Modifier.weight(1f),
                        Kind.MAIN,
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

/** 弹层顶上：标题、一行小字。 */
@Composable
private fun Head(title: String, meta: String, bad: Boolean = false) {
    val p = kuai
    Column(Modifier.fillMaxWidth().padding(start = EDGE, end = EDGE, bottom = 8.dp)) {
        Text(title, color = p.fg, fontSize = 20.sp, lineHeight = 28.sp, fontWeight = FontWeight.SemiBold)
        if (meta.isNotEmpty()) Text(meta, color = if (bad) p.bad else p.mute, fontSize = 14.sp, lineHeight = 20.sp, modifier = Modifier.padding(top = 2.dp))
    }
}

/** 更新说明：安卓版的改动；电脑版和主机的折着（没有安卓版的改动时展开）；完整的在发布页上。 */
@Composable
private fun Notes(release: Updater.Release, onPage: () -> Unit) {
    val p = kuai
    var more by remember(release.version) { mutableStateOf(release.phone.isEmpty()) }
    if (release.phone.isNotEmpty()) {
        SectionLabel(stringResource(R.string.update_phone), first = true)
        Bullets(release.phone)
    }
    if (release.other.isNotEmpty()) {
        SectionLabel(stringResource(R.string.update_others, release.other.size), first = release.phone.isEmpty(), onClick = { more = !more }) {
            Ico(if (more) R.drawable.ic_chevron_up else R.drawable.ic_chevron_down, p.dim, size = 16.dp)
        }
        if (more) Bullets(release.other)
    }
    Row(
        Modifier
            .padding(start = EDGE - 6.dp, top = 6.dp)
            .tap(shape = RoundedCornerShape(12.dp), onClick = onPage)
            .padding(horizontal = 6.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(7.dp),
    ) {
        Text(stringResource(R.string.update_full_notes), color = p.fg, fontSize = 15.sp, textDecoration = TextDecoration.Underline)
        Ico(R.drawable.ic_external_link, p.mute, size = 16.dp)
    }
}

@Composable
private fun Bullets(lines: List<String>) {
    val p = kuai
    Column(Modifier.padding(horizontal = EDGE), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        lines.forEach { line ->
            Row {
                // 对齐第一行文字的中线（行高 24）
                Box(
                    Modifier
                        .padding(top = 10.dp)
                        .size(5.dp)
                        .background(p.dim, CircleShape),
                )
                Spacer(Modifier.size(11.dp))
                Text(line, color = p.fg, fontSize = 15.5.sp, lineHeight = 24.sp)
            }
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
            .padding(start = EDGE, end = EDGE, top = 10.dp, bottom = 10.dp)
            .fillMaxWidth()
            .height(5.dp)
            .clip(CircleShape)
            .background(p.fg.copy(alpha = 0.14f)),
    ) {
        Box(Modifier.fillMaxWidth(shown).fillMaxHeight().background(p.fg, CircleShape))
    }
    Row(Modifier.fillMaxWidth().padding(horizontal = EDGE)) {
        Text("${megabytes(done)} / ${megabytes(total)}", color = p.mute, fontSize = 14.sp, modifier = Modifier.weight(1f))
        Text("${(fraction * 100).toInt()}%", color = p.mute, fontSize = 14.sp)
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
    val c = check
    val failed = (c as? Updater.Check.Failed)?.takeIf { r == null }
    RowItem(
        stringResource(R.string.update_check),
        sub = failed?.reason.orEmpty(),
        subLines = 3,
        onClick = { if (r != null) onRelease() else updater.check() },
    ) {
        when {
            c is Updater.Check.Running && r == null -> {
                Tail(stringResource(R.string.update_checking))
                Sticks(18.dp)
            }
            r != null -> {
                val (text, color) = when {
                    now is Phase.Downloading -> stringResource(R.string.update_downloading, percent(now)) to p.mute
                    now == Phase.Ready || now == Phase.Installing -> stringResource(R.string.update_downloaded, r.version) to p.fg
                    now is Phase.Failed -> stringResource(R.string.update_failed) to p.bad
                    else -> listOfNotNull(
                        stringResource(R.string.update_new, r.version),
                        if (r.version == skipped) stringResource(R.string.update_skipped_mark) else null,
                    ).joinToString(" · ") to p.fg
                }
                Tail(text, color)
                Ico(R.drawable.ic_chevron_right, p.dim, size = 16.dp)
            }
            failed != null -> Tail(stringResource(R.string.update_check_failed), p.bad)
            c is Updater.Check.Done -> Tail(stringResource(R.string.update_latest_at, whenText((c.at / 1000).toULong())))
        }
    }
}

/** 字节数写成 MB，一位小数。 */
private fun megabytes(bytes: Long): String = String.format(Locale.ROOT, "%.1f MB", bytes.coerceAtLeast(0) / 1048576.0)
