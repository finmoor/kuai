package io.github.finmoor.kuai.ui

import android.os.SystemClock
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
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
import io.github.finmoor.kuai.core.QuotaRing
import io.github.finmoor.kuai.core.QuotaRow
import io.github.finmoor.kuai.core.QuotaSpan
import io.github.finmoor.kuai.front.Tool
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.temporal.ChronoUnit
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

/** 多久重读一次（App 在前台时）。主机上存着几分钟内读到的，重读不一定真去问程序。 */
private const val EVERY_MS = 5 * 60_000L

/** 额度：一台主机上各个订阅的，或者一个会话用的那个的（`read` 是怎么读）。 */
@Stable
class QuotaHolder(private val useCard: (QuotaRow) -> String = { "" }, private val read: (refresh: Boolean) -> QuotaBoard) {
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

    /** 重置卡没用成的原因 */
    var cardFailed by mutableStateOf("")

    /** 正在用哪一行的重置卡（[QuotaRow.cardsFrom]） */
    var using by mutableStateOf("")
        private set

    /** 用掉 [row] 的一张重置卡，再读一次 */
    suspend fun use(row: QuotaRow) {
        if (using.isNotEmpty()) return
        withContext(NonCancellable) {
            cardFailed = ""
            using = row.cardsFrom
            call { useCard(row) }.onSuccess { cardFailed = it }.onFailure { cardFailed = it.reason() }
        }
        load(refresh = false)
        using = ""
    }

    /** 一次读一份，后来的等前一份回来 */
    private val turn = Mutex()

    suspend fun load(refresh: Boolean) = turn.withLock {
        loading = true
        // 切到后台、断线时协程取消，主机却还在读：照样等它回来、记下来，不然一直停在「正在读」，以后都不读了
        withContext(NonCancellable) {
            call { read(refresh) }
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

/** 主机 [host] 上全部账号的额度，给了 [session] 的是那个会话的账号：连着、App 在前台时读，隔 [EVERY_MS] 重读；换主机、断开时
 * 清掉。 */
@Composable
fun rememberQuota(core: Core?, host: String?, connected: Boolean, session: String = ""): QuotaHolder {
    val holder = remember(core, host, session) {
        QuotaHolder(useCard = { row -> if (core == null || host == null) "" else core.useResetCard(host, row.cardsFrom) }) { refresh ->
            when {
                core == null || host == null -> QuotaBoard(emptyList(), 0uL, 0u)
                session.isEmpty() -> core.quotas(host, refresh)
                else -> core.sessionQuota(host, session, refresh)
            }
        }
    }
    val owner = LocalLifecycleOwner.current
    LaunchedEffect(holder, connected) {
        if (core == null || host == null || !connected) return@LaunchedEffect
        owner.lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            while (true) {
                holder.load(refresh = false)
                delay(EVERY_MS)
            }
        }
    }
    return holder
}

/** 额度：每个账号一块，左边双圈（外圈 5 小时，内圈本周），右边各档用了多少、什么时候重置；最下面是什么时候读的。[own]
 * 只有一个会话的账号时，点「全部账号」换成 [every] 读的。 */
@Composable
fun QuotaSheet(own: QuotaHolder, onDismiss: () -> Unit, every: (@Composable () -> QuotaHolder)? = null) {
    val p = kuai
    val scope = rememberCoroutineScope()
    var all by remember { mutableStateOf(false) }
    val whole = if (all && every != null) every() else own
    // 全部的还没读到时留着这一个
    val holder = if (whole.board == null && whole.error == null) own else whole
    val total = own.board?.total?.toInt() ?: 0
    // 正在用的在最前
    val first = own.board?.rows?.firstOrNull()?.name
    val rows = holder.board?.rows.orEmpty().sortedBy { every != null && it.name != first }
    var asking by remember { mutableStateOf<QuotaRow?>(null) }
    // 上回没用成的原因，再打开时不留着
    DisposableEffect(holder) { onDispose { holder.cardFailed = "" } }
    asking?.let { row ->
        Confirm(stringResource(R.string.reset_card_use), row.cardsAsk, stringResource(R.string.use), danger = false, onDismiss = { asking = null }) {
            asking = null
            scope.launch { holder.use(row) }
        }
    }
    Sheet(onDismiss, stringResource(R.string.quota)) {
        Column(Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState())) {
            rows.forEach { row -> Account(row, holder.using) { asking = row } }
            if (holder.cardFailed.isNotEmpty()) SheetText(holder.cardFailed, p.wait)
        }
        Row(
            Modifier.fillMaxWidth().heightIn(min = 40.dp).padding(horizontal = EDGE),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            val error = holder.error
            if (every != null && total > 1) {
                val label = if (all) stringResource(R.string.collapse) else stringResource(R.string.all_accounts, total)
                Box(Modifier.offset(x = (-10).dp)) { TextLink(label) { all = !all } }
            }
            Text(
                if (error != null) stringResource(R.string.quota_failed, error) else readText(holder),
                color = if (error != null) p.wait else p.mute,
                fontSize = 14.sp,
                lineHeight = 20.sp,
                textAlign = if (every != null) TextAlign.End else TextAlign.Start,
                modifier = Modifier.weight(1f),
            )
            RoundButton(R.drawable.ic_refresh_cw, stringResource(R.string.refresh), Modifier.offset(x = 9.dp), Round.BARE, 36.dp, 18.dp, busy = whole.loading) {
                scope.launch { whole.load(refresh = true) }
            }
        }
    }
}

/** 会话顶栏的程序图标，外面两圈是它的额度（外圈 5 小时，内圈本周），点开只看这个账号；没有额度的只有图标。更新失败右下角带
 * 感叹号。 */
@Composable
internal fun ToolQuota(tool: Tool, holder: QuotaHolder, onOpen: () -> Unit) {
    val p = kuai
    val row = holder.board?.rows?.firstOrNull()
    if (row == null) {
        // AI 程序的先留出双圈的位置，读到时标题不移动
        val wide = tool is Tool.Program || tool is Tool.Agent
        Box(if (wide) Modifier.close().size(40.dp) else Modifier, contentAlignment = Alignment.Center) { ToolIco(tool, 20.dp) }
        return
    }
    val said = listOf(stringResource(R.string.quota)) + row.windows.map { "${it.label} ${it.used}%" }
    Box(Modifier.close().tap(said.joinToString(" "), onClick = onOpen).size(40.dp), contentAlignment = Alignment.Center) {
        if (row.outer == null && row.inner == null) {
            ToolIco(tool, 20.dp)
        } else {
            Rings(row.outer?.toInt(), row.inner?.toInt(), toolTint(tool), 38.dp) { ToolIco(tool, 15.dp) }
        }
        if (row.error.isNotEmpty()) {
            Box(Modifier.align(Alignment.BottomEnd).size(17.dp).background(p.bg, CircleShape), contentAlignment = Alignment.Center) {
                Ico(R.drawable.ic_triangle_alert, p.wait, 14.dp)
            }
        }
    }
}

/** 圆圈自己带着留白：往两边的返回按钮、标题靠近一点。 */
private fun Modifier.close() = layout { inner, constraints ->
    val got = inner.measure(constraints)
    val (left, right) = 6.dp.roundToPx() to 3.dp.roundToPx()
    layout(got.width - left - right, got.height) { got.place(-left, 0) }
}

/** 「刚刚更新」「5 分钟前更新」；还没读到是「正在更新…」。弹层开着时不跟着走（重读、重开时更新）。 */
@Composable
private fun readText(holder: QuotaHolder): String {
    if (holder.board == null) return stringResource(R.string.quota_reading)
    val minutes = ((SystemClock.elapsedRealtime() - holder.readAt) / 60_000).coerceAtLeast(0)
    return if (minutes < 1) stringResource(R.string.quota_read_now) else stringResource(R.string.quota_read_ago, minutes.toInt())
}

@Composable
private fun Account(row: QuotaRow, using: String, onUse: () -> Unit) {
    val p = kuai
    Row(
        Modifier.fillMaxWidth().padding(start = EDGE, end = EDGE, top = 12.dp, bottom = 16.dp),
        horizontalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        Rings(row.outer?.toInt(), row.inner?.toInt(), toolTint(row.tool)) { ToolIco(row.tool, 20.dp) }
        Column(Modifier.weight(1f)) {
            Row(Modifier.heightIn(min = 28.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(9.dp)) {
                Text(
                    row.name,
                    color = p.fg,
                    fontSize = 16.sp,
                    fontWeight = FontWeight.Medium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f, fill = false),
                )
                if (row.plan.isNotEmpty()) Text(row.plan, color = p.mute, fontSize = 13.5.sp, maxLines = 1)
            }
            Windows(row.windows, toolTint(row.tool))
            if (row.extra.isNotEmpty()) Note(stringResource(R.string.extra_usage), row.extra)
            row.cards?.let { n ->
                Note(stringResource(R.string.reset_cards), pluralStringResource(R.plurals.cards, n.toInt(), n.toInt()), cardsUntil(n.toInt(), row.cardsUntil)) {
                    // 文字和上面几行右边对齐
                    if (row.cardsAsk.isNotEmpty()) {
                        val text = stringResource(if (using == row.cardsFrom) R.string.using_card else R.string.use)
                        Box(Modifier.offset(x = 10.dp)) { TextLink(text, enabled = using.isEmpty(), onClick = onUse) }
                    }
                }
            }
            if (row.cardsHint.isNotEmpty()) Note(row.cardsHint, "")
            if (row.error.isNotEmpty()) {
                Row(Modifier.padding(top = 4.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Ico(R.drawable.ic_triangle_alert, p.wait, 15.dp, Modifier.padding(top = 3.dp))
                    Text(stringResource(R.string.quota_failed, row.error), color = p.wait, fontSize = 14.sp, lineHeight = 20.sp)
                }
            }
        }
    }
}

/** 各档下面的一行：额外用量、重置卡。和各档的名称对齐，[small] 写在名称下面。 */
@Composable
private fun Note(label: String, value: String, small: String = "", after: @Composable () -> Unit = {}) {
    val p = kuai
    Row(Modifier.fillMaxWidth().heightIn(min = 30.dp).padding(start = 23.dp), verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f).padding(end = 10.dp)) {
            Text(label, color = p.mute, fontSize = 15.sp, lineHeight = 22.sp)
            if (small.isNotEmpty()) Text(small, color = p.mute, fontSize = 13.sp, lineHeight = 18.sp)
        }
        if (value.isNotEmpty()) Text(value, color = p.fg, fontSize = 15.sp, lineHeight = 22.sp, textAlign = TextAlign.End)
        after()
    }
}

/** 最早的那张重置卡哪天到期；没有卡、不知道的是空的。 */
@Composable
private fun cardsUntil(n: Int, until: ULong): String {
    if (n == 0 || until == 0uL) return ""
    val at = Instant.ofEpochSecond(until.toLong()).atZone(ZoneId.systemDefault())
    return stringResource(R.string.cards_until, at.monthValue, at.dayOfMonth)
}

/** 各档一行：在哪一圈、名称、用了多少、什么时候重置。放不下（字号大、名称长）时重置时刻写在名称下面。 */
@Composable
private fun Windows(windows: List<QuotaSpan>, tint: Color) = BoxWithConstraints {
    val p = kuai
    val digits = LocalTextStyle.current.copy(fontSize = 15.sp, lineHeight = 22.sp, fontFeatureSettings = "tnum")
    val small = digits.copy(fontSize = 13.sp)
    val measurer = rememberTextMeasurer()
    val resets = windows.map { if (it.resets > 0uL) stringResource(R.string.resets_at, resetTime(it.resets)) else "" }
    val density = LocalDensity.current
    fun widest(texts: List<String>, style: TextStyle) = with(density) { (texts.maxOfOrNull { measurer.measure(it, style, maxLines = 1).size.width } ?: 0).toDp() + 1.dp }
    val last = widest(resets, small)
    val part = widest(windows.map { "${it.used}%" } + "88%", digits)
    val row = 23.dp + widest(windows.map { it.label }, digits) + 10.dp + part + 14.dp + last <= maxWidth
    Column {
        windows.forEachIndexed { i, w ->
            val used = w.used.toInt()
            // 从这一行起只算哪组模型的
            if (w.head.isNotEmpty()) Text(w.head, color = p.fg, style = digits, modifier = Modifier.padding(start = 23.dp, top = 6.dp, bottom = 1.dp))
            Row(
                Modifier.fillMaxWidth().heightIn(min = 30.dp).padding(vertical = if (row) 0.dp else 3.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                // 哪一圈：外圈大、内圈小，不在圈上的空着
                Box(Modifier.padding(end = 10.dp).size(13.dp), contentAlignment = Alignment.Center) {
                    when (w.ring) {
                        QuotaRing.OUTER -> Box(Modifier.size(13.dp).border(2.5.dp, tint, CircleShape))
                        QuotaRing.INNER -> Box(Modifier.size(8.dp).border(2.5.dp, innerTint(tint), CircleShape))
                        QuotaRing.OFF -> {}
                    }
                }
                Column(Modifier.weight(1f).padding(end = 10.dp)) {
                    Text(w.label, color = p.mute, style = digits)
                    if (!row && resets[i].isNotEmpty()) Text(resets[i], color = p.mute, style = small.copy(lineHeight = 18.sp))
                }
                Text("$used%", color = usedColor(used, p.fg), style = digits, textAlign = TextAlign.End, maxLines = 1, softWrap = false, modifier = Modifier.width(part))
                if (row) Text(resets[i], color = p.mute, style = small, textAlign = TextAlign.End, maxLines = 1, softWrap = false, modifier = Modifier.padding(start = 14.dp).width(last))
            }
        }
    }
}

/** 重置的时刻：今天的写钟点，七天以内的写星期，再往后写日期。 */
private fun resetTime(secs: ULong): String {
    val at = Instant.ofEpochSecond(secs.toLong()).atZone(ZoneId.systemDefault())
    val time = at.format(DateTimeFormatter.ofPattern("HH:mm"))
    return when (ChronoUnit.DAYS.between(LocalDate.now(), at.toLocalDate())) {
        0L -> time
        in 1L..6L -> at.format(DateTimeFormatter.ofPattern("EEE ")) + time
        else -> at.format(DateTimeFormatter.ofPattern("M/d ")) + time
    }
}
