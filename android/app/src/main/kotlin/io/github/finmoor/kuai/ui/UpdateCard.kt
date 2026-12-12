package io.github.finmoor.kuai.ui

import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.Updater
import io.github.finmoor.kuai.Updater.Phase
import java.util.Locale

/** 收起时显示几条更新说明 */
private const val FOLDED_NOTES = 3

/**
 * 有新版时的卡片：版本、大小、更新说明，「更新」以后在卡片里走下载进度、等权限、安装。
 * [home] 首页上的能点「稍后」收起这一版（设置页里的一直显示）。
 */
@Composable
fun UpdateCard(updater: Updater, home: Boolean, modifier: Modifier = Modifier) {
    val release by updater.release.collectAsState()
    val phase by updater.phase.collectAsState()
    val skipped by updater.skipped.collectAsState()
    // 收起的动画里还要画上一版
    var last by remember { mutableStateOf(release) }
    release?.let { last = it }
    val shown = release != null && (!home || release?.version != skipped || phase != Phase.Idle)
    AnimatedVisibility(
        shown,
        modifier = modifier,
        enter = fadeIn() + expandVertically(),
        exit = fadeOut() + shrinkVertically(),
    ) {
        val r = last ?: return@AnimatedVisibility
        Card(updater, r, phase, home)
    }
}

@Composable
private fun Card(updater: Updater, release: Updater.Release, phase: Phase, home: Boolean) {
    val p = kuai
    val shape = RoundedCornerShape(18.dp)
    Column(
        Modifier
            .padding(start = 12.dp, end = 12.dp, bottom = 10.dp)
            .fillMaxWidth()
            .clip(shape)
            .background(p.surf)
            // 左上角一点主色光
            .drawBehind {
                drawRect(
                    Brush.radialGradient(
                        listOf(p.tonal, Color.Transparent),
                        center = Offset(0f, 0f),
                        radius = size.width * 0.75f,
                    ),
                )
            }
            .border(1.dp, p.acc.copy(alpha = if (p.dark) 0.3f else 0.2f), shape)
            .padding(start = 16.dp, end = 8.dp, top = 14.dp, bottom = 16.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Badge()
            Spacer(Modifier.size(12.dp))
            Column(Modifier.weight(1f)) {
                Text(
                    stringResource(R.string.update_available, release.version),
                    color = p.fg,
                    fontSize = 16.sp,
                    fontWeight = FontWeight.SemiBold,
                )
                Text(
                    stringResource(R.string.update_current, updater.current, megabytes(release.size)),
                    color = p.mute,
                    fontSize = 13.sp,
                )
            }
            when {
                phase is Phase.Downloading -> Close(stringResource(R.string.update_cancel)) { updater.cancel() }
                home && phase != Phase.Installing ->
                    Close(stringResource(R.string.update_later)) { updater.skip() }
                else -> Spacer(Modifier.size(40.dp))
            }
        }
        Column(Modifier.padding(end = 8.dp)) {
            if (release.notes.isNotEmpty()) Notes(release.notes)
            Spacer(Modifier.height(16.dp))
            AnimatedContent(
                phase,
                contentKey = { it.javaClass },
                transitionSpec = { fadeIn(tween(180)) togetherWith fadeOut(tween(120)) },
                label = "phase",
            ) { now -> Action(updater, now) }
        }
    }
}

/** 主色渐变的下载标记。 */
@Composable
private fun Badge() {
    val p = kuai
    val shape = RoundedCornerShape(13.dp)
    Box(
        Modifier
            .size(42.dp)
            .shadow(8.dp, shape, ambientColor = p.accGlow, spotColor = p.accGlow)
            .clip(shape)
            .background(Brush.verticalGradient(listOf(p.accHigh, p.accFill))),
        contentAlignment = Alignment.Center,
    ) {
        Ico(R.drawable.ic_download, p.onAcc, size = 21.dp)
    }
}

@Composable
private fun Close(label: String, onClick: () -> Unit) {
    Box(
        Modifier
            .size(40.dp)
            .clip(CircleShape)
            .clickable(onClick = onClick)
            .semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) {
        Ico(R.drawable.ic_x, kuai.mute, size = 19.dp)
    }
}

@Composable
private fun Notes(notes: List<String>) {
    val p = kuai
    var all by remember { mutableStateOf(false) }
    Column(Modifier.padding(top = 12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        (if (all) notes else notes.take(FOLDED_NOTES)).forEach { line ->
            Row {
                // 和第一行文字的中线对齐（行高 21）
                Box(
                    Modifier
                        .padding(top = 8.dp, start = 2.dp)
                        .size(5.dp)
                        .background(p.accText.copy(alpha = 0.75f), CircleShape),
                )
                Spacer(Modifier.size(10.dp))
                Text(line, color = p.fg, fontSize = 14.sp, lineHeight = 21.sp)
            }
        }
        if (!all && notes.size > FOLDED_NOTES) {
            Text(
                stringResource(R.string.update_more, notes.size - FOLDED_NOTES),
                color = p.accText,
                fontSize = 13.5.sp,
                fontWeight = FontWeight.Medium,
                modifier = Modifier
                    .offset(x = 9.dp)
                    .clip(RoundedCornerShape(8.dp))
                    .clickable { all = true }
                    .padding(horizontal = 8.dp, vertical = 2.dp),
            )
        }
    }
}

/** 卡片下半：按进行到哪一步换。 */
@Composable
private fun Action(updater: Updater, phase: Phase) {
    val p = kuai
    val context = LocalContext.current
    when (phase) {
        Phase.Idle -> WideButton(stringResource(R.string.update_now)) { updater.update(context) }
        is Phase.Downloading -> Progress(phase.done, phase.total)
        Phase.NeedPermission -> Column {
            Hint(R.drawable.ic_shield_alert, stringResource(R.string.update_permission), p.mute)
            Spacer(Modifier.height(12.dp))
            WideButton(stringResource(R.string.update_allow)) { updater.allowInstalls(context) }
        }
        Phase.Installing -> Row(
            Modifier
                .fillMaxWidth()
                .height(44.dp)
                .clip(RoundedCornerShape(14.dp))
                .background(p.tonal),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.Center,
        ) {
            Spinner(16.dp)
            Spacer(Modifier.size(10.dp))
            Text(stringResource(R.string.update_installing), color = p.accText, fontSize = 14.5.sp, fontWeight = FontWeight.Medium)
        }
        is Phase.Failed -> Column {
            Hint(R.drawable.ic_triangle_alert, phase.reason, p.red)
            Spacer(Modifier.height(12.dp))
            WideButton(stringResource(R.string.update_retry)) { updater.update(context) }
        }
    }
}

@Composable
private fun Progress(done: Long, total: Long) {
    val p = kuai
    val fraction = if (total > 0) (done.toFloat() / total).coerceIn(0f, 1f) else 0f
    // 进度来得密：用弹簧接着当前速度走，缓动每次从头起步会越落越远
    val shown by animateFloatAsState(fraction, spring(stiffness = Spring.StiffnessMediumLow), label = "progress")
    Column(Modifier.fillMaxWidth()) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(
                stringResource(R.string.update_downloading, (fraction * 100).toInt()),
                color = p.fg,
                fontSize = 14.sp,
                fontWeight = FontWeight.Medium,
                modifier = Modifier.weight(1f),
            )
            Text("${megabytes(done, zero = true)} / ${megabytes(total)}", color = p.mute, fontSize = 12.5.sp)
        }
        Spacer(Modifier.height(10.dp))
        Box(
            Modifier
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
    }
}

@Composable
private fun Hint(icon: Int, text: String, color: Color) {
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Ico(icon, color, size = 16.dp, modifier = Modifier.padding(top = 2.dp))
        Text(text, color = color, fontSize = 13.5.sp, lineHeight = 20.sp)
    }
}

/** 占满一行的主按钮。 */
@Composable
private fun WideButton(text: String, onClick: () -> Unit) {
    val p = kuai
    val shape = RoundedCornerShape(14.dp)
    Box(
        Modifier
            .fillMaxWidth()
            .height(44.dp)
            .shadow(6.dp, shape, ambientColor = p.accGlow, spotColor = p.accGlow)
            .clip(shape)
            .background(Brush.verticalGradient(listOf(p.accHigh, p.accFill)))
            .clickable(onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Text(text, color = p.onAcc, fontSize = 15.sp, fontWeight = FontWeight.SemiBold)
    }
}

/** 设置页「关于」里的一行：点一下问一次，右边是结果。 */
@Composable
fun UpdateCheckRow(updater: Updater) {
    val p = kuai
    val check by updater.check.collectAsState()
    val release by updater.release.collectAsState()
    Row(
        Modifier
            .fillMaxWidth()
            .clickable { updater.check() }
            .padding(horizontal = 16.dp, vertical = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Text(stringResource(R.string.update_check), color = p.fg, fontSize = 15.5.sp)
            // 已经知道有新版的，这次没问成不要紧，不提
            (check as? Updater.Check.Failed)?.takeIf { release == null }?.let {
                Text(it.reason, color = p.mute, fontSize = 12.5.sp, modifier = Modifier.padding(top = 2.dp))
            }
        }
        Spacer(Modifier.size(12.dp))
        val now = check
        val r = release
        when {
            now is Updater.Check.Running -> {
                Spinner(14.dp)
                Spacer(Modifier.size(8.dp))
                Text(stringResource(R.string.update_checking), color = p.mute, fontSize = 13.5.sp)
            }
            r != null -> Text(
                stringResource(R.string.update_new, r.version),
                color = p.accText,
                fontSize = 13.5.sp,
                fontWeight = FontWeight.Medium,
            )
            now is Updater.Check.Failed -> Text(stringResource(R.string.update_check_failed), color = p.red, fontSize = 13.5.sp)
            now is Updater.Check.Done -> Text(
                stringResource(R.string.update_latest) + " · " + whenText((now.at / 1000).toULong()),
                color = p.mute,
                fontSize = 13.5.sp,
            )
            else -> Ico(R.drawable.ic_refresh_cw, p.dim, size = 17.dp)
        }
    }
}

/** 大小写成 MB；不知道（0）的写「—」，[zero] 时照写 0。 */
private fun megabytes(bytes: Long, zero: Boolean = false): String =
    if (bytes <= 0 && !zero) "—" else String.format(Locale.ROOT, "%.1f MB", bytes / 1048576.0)
