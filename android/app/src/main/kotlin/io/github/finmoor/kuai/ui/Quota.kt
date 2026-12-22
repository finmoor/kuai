package io.github.finmoor.kuai.ui

import android.os.SystemClock
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.QuotaBoard
import io.github.finmoor.kuai.core.QuotaRow
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.delay
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.format.DateTimeFormatter

/** 多久重读一次（App 在前台时）。主机上存着几分钟内读到的，重读不一定真去问程序。 */
private const val EVERY_MS = 5 * 60_000L

/** 已用到这么多变黄（同电脑版）。 */
private const val HIGH = 75

/** 一台主机上各个订阅的额度：首页顶栏的环、点开的弹层都读它。 */
@Stable
class QuotaHolder {
    var board by mutableStateOf<QuotaBoard?>(null)
        private set

    /** 正在读 */
    var loading by mutableStateOf(false)
        private set

    /** 整个没读到的原因；[board] 还是之前读到的 */
    var error by mutableStateOf<String?>(null)
        private set

    /** [board] 是什么时刻读到的（开机以来的毫秒数，已减去主机说的「多久以前」） */
    var readAt by mutableLongStateOf(0L)
        private set

    /** 一次读一份，后来的等前一份回来 */
    private val turn = Mutex()

    suspend fun load(core: Core, host: String, refresh: Boolean) = turn.withLock {
        loading = true
        // 切到后台、断线时协程取消，主机却还在读：照样等它回来、记下来，不然一直停在「正在读」，以后都不读了
        withContext(NonCancellable) {
            call { core.quotas(host, refresh) }
                .onSuccess {
                    board = it
                    readAt = SystemClock.elapsedRealtime() - it.age.toLong() * 1000
                    error = null
                }
                .onFailure { error = it.reason() }
            loading = false
        }
    }
}

/** 主机 [host] 的额度：连着、App 在前台时读，隔 [EVERY_MS] 重读；换主机、断开时清掉。 */
@Composable
fun rememberQuota(core: Core?, host: String?, connected: Boolean): QuotaHolder {
    val holder = remember(host) { QuotaHolder() }
    val owner = LocalLifecycleOwner.current
    LaunchedEffect(core, host, connected) {
        if (core == null || host == null || !connected) return@LaunchedEffect
        owner.lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            while (true) {
                holder.load(core, host, refresh = false)
                delay(EVERY_MS)
            }
        }
    }
    return holder
}

@Composable
private fun tone(used: Int): Color = when {
    used >= 100 -> kuai.red
    used >= HIGH -> kuai.wait
    else -> kuai.accText
}

/** 首页顶栏的环：画各订阅里用得最多的那一行的数。没有能查额度的订阅时不画。 */
@Composable
fun QuotaRing(holder: QuotaHolder, onClick: () -> Unit) {
    val board = holder.board?.takeIf { it.rows.isNotEmpty() } ?: return
    val p = kuai
    val used = board.worst.toInt()
    val color = tone(used)
    val label = stringResource(R.string.quota_ring, used)
    // 底圈：首页的底色上各层灰都太淡，用半透明的次要文字色
    val track = p.mute.copy(alpha = 0.22f)
    Box(
        Modifier.size(48.dp).clip(CircleShape).clickable(onClick = onClick).semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) {
        Canvas(Modifier.size(22.dp)) {
            val width = 3.dp.toPx()
            val inset = Offset(width / 2, width / 2)
            val box = Size(size.width - width, size.height - width)
            drawArc(track, 0f, 360f, useCenter = false, topLeft = inset, size = box, style = Stroke(width))
            drawArc(
                color,
                startAngle = -90f,
                sweepAngle = 360f * used.coerceIn(0, 100) / 100f,
                useCenter = false,
                topLeft = inset,
                size = box,
                style = Stroke(width, cap = StrokeCap.Round),
            )
        }
    }
}

/** 点开环的弹层：每个订阅一块，列出各档用了多少、什么时候重置。 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun QuotaSheet(holder: QuotaHolder, hostName: String, onRefresh: () -> Unit, onDismiss: () -> Unit) {
    val p = kuai
    val board = holder.board
    Sheet(onDismiss) {
        Row(
            Modifier.fillMaxWidth().padding(start = 20.dp, end = 8.dp, top = 4.dp, bottom = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            // 字号大时主机名和读取时间换到标题下面，不截断
            FlowRow(
                Modifier.weight(1f),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
                itemVerticalAlignment = Alignment.CenterVertically,
            ) {
                Text(stringResource(R.string.quota), color = p.fg, fontSize = 18.sp, fontWeight = FontWeight.SemiBold)
                Text(
                    listOf(hostName, readText(holder)).filter { it.isNotEmpty() }.joinToString(" · "),
                    color = p.mute,
                    fontSize = 12.5.sp,
                )
            }
            val refresh = stringResource(R.string.refresh)
            Box(
                Modifier
                    .size(44.dp)
                    .clip(CircleShape)
                    .clickable(enabled = !holder.loading, onClick = onRefresh)
                    .semantics { contentDescription = refresh },
                contentAlignment = Alignment.Center,
            ) {
                Ico(R.drawable.ic_refresh_cw, if (holder.loading) p.dim else p.fg, size = 20.dp, modifier = Modifier.rotate(spin(holder.loading)))
            }
        }
        holder.error?.let {
            Text(
                stringResource(R.string.quota_failed, it),
                color = p.waitText,
                fontSize = 13.sp,
                modifier = Modifier.padding(horizontal = 20.dp).padding(bottom = 8.dp),
            )
        }
        Column(
            Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(bottom = 8.dp),
        ) {
            board?.rows?.forEachIndexed { i, row ->
                if (i > 0) Box(Modifier.padding(horizontal = 20.dp).fillMaxWidth().height(1.dp).background(p.line))
                Account(row)
            }
        }
    }
}

/** 刷新时图标转着。 */
@Composable
private fun spin(on: Boolean): Float {
    if (!on) return 0f
    val turn by rememberInfiniteTransition(label = "quota").animateFloat(
        0f,
        360f,
        infiniteRepeatable(tween(900, easing = LinearEasing), RepeatMode.Restart),
        label = "quota",
    )
    return turn
}

/** 「刚刚读取」「5 分钟前读取」；还没读到是空的。弹层开着时不跟着走（重读、重开时更新）。 */
@Composable
private fun readText(holder: QuotaHolder): String {
    if (holder.board == null) return ""
    val minutes = ((SystemClock.elapsedRealtime() - holder.readAt) / 60_000).coerceAtLeast(0)
    return if (minutes < 1) stringResource(R.string.quota_read_now) else stringResource(R.string.quota_read_ago, minutes.toInt())
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Account(row: QuotaRow) {
    val p = kuai
    Column(Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 14.dp)) {
        // 名称长、字号大时订阅和用量换到下一行，不截断数字
        FlowRow(
            Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(2.dp),
            itemVerticalAlignment = Alignment.CenterVertically,
        ) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Ico(toolIcon(row.tool), p.fg, size = 20.dp)
                Text(row.name, color = p.fg, fontSize = 15.5.sp, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                if (row.plan.isNotEmpty()) Text(row.plan, color = p.dim, fontSize = 12.5.sp, maxLines = 1)
            }
            Spacer(Modifier.weight(1f))
            // 只有一档的，下面那一行就是它，不重复写
            if (row.windows.size > 1) {
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text(row.label, color = p.mute, fontSize = 13.sp, maxLines = 1)
                    Text("${row.used}%", color = tone(row.used.toInt()).takeIf { row.used.toInt() >= HIGH } ?: p.fg, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
                }
            }
        }
        row.windows.forEach { w ->
            val used = w.used.toInt()
            // 百分比固定在右边；档名和重置时刻放不下（字号大、档名长）时重置时刻换到下一行
            Row(Modifier.fillMaxWidth().padding(top = 10.dp), verticalAlignment = Alignment.Top) {
                FlowRow(
                    Modifier.weight(1f),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    itemVerticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(w.label, color = p.mute, fontSize = 13.sp, modifier = Modifier.padding(end = 10.dp))
                    if (w.resets > 0uL) {
                        Text(stringResource(R.string.resets_at, resetTime(w.resets)), color = p.dim, fontSize = 12.5.sp)
                    }
                }
                Text(
                    "$used%",
                    color = if (used >= HIGH) tone(used) else p.fg,
                    fontSize = 13.sp,
                    fontWeight = FontWeight.SemiBold,
                    modifier = Modifier.padding(start = 10.dp).widthIn(min = 40.dp),
                    textAlign = TextAlign.End,
                    maxLines = 1,
                    softWrap = false,
                )
            }
            Box(Modifier.padding(top = 5.dp).fillMaxWidth().height(4.dp).background(p.track, RoundedCornerShape(2.dp))) {
                Box(Modifier.fillMaxWidth(used.coerceIn(0, 100) / 100f).height(4.dp).background(tone(used), RoundedCornerShape(2.dp)))
            }
        }
        if (row.error.isNotEmpty()) {
            Text(
                stringResource(R.string.quota_failed, row.error),
                color = p.waitText,
                fontSize = 12.5.sp,
                modifier = Modifier.padding(top = 8.dp),
            )
        }
    }
}

/** 重置的时刻：今天的写钟点，别的天写日期。 */
private fun resetTime(secs: ULong): String {
    val at = Instant.ofEpochSecond(secs.toLong()).atZone(ZoneId.systemDefault())
    val time = at.format(DateTimeFormatter.ofPattern("HH:mm"))
    return if (at.toLocalDate() == LocalDate.now()) time else at.format(DateTimeFormatter.ofPattern("M/d ")) + time
}
