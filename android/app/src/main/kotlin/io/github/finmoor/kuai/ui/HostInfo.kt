package io.github.finmoor.kuai.ui

import android.os.SystemClock
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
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
import io.github.finmoor.kuai.core.HostUses
import io.github.finmoor.kuai.core.LoadListener
import io.github.finmoor.kuai.core.LoadWatch
import io.github.finmoor.kuai.core.UsesListener
import io.github.finmoor.kuai.front.InfoView
import io.github.finmoor.kuai.front.Meter
import io.github.finmoor.kuai.front.ProcessView
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

// 主机信息：主机页的一组占用、会话占用、「概览」，SSH 主机详情里的「负载」。写成什么字、哪里换颜色由核心定
// （crates/fr-front 的 system、uses）。

/** CPU 曲线画多久的 */
private const val SPAN_MS = 5 * 60_000L

/** 隔这么久没来的断开画 */
private const val GAP_MS = 12_000L

/** 「占用最多的进程」几行：还没读到时也占着这么高 */
private const val TOP = 5

/** 数字各位一样宽：更新时不左右跳 */
private val TABULAR = TextStyle(fontFeatureSettings = "tnum")

/** 某一刻的 CPU 占用。 */
internal class CpuSample(val at: Long, val percent: Int)

/** 核心推来的一台主机的占用（在 Rust 的线程上写）。 */
internal class LoadFeed : LoadListener {
    val info = MutableStateFlow<InfoView?>(null)
    /** 最近 5 分钟的 CPU 占用 */
    val past = MutableStateFlow<List<CpuSample>>(emptyList())
    /** 这台读不了（SSH 主机不是 Linux） */
    val none = MutableStateFlow(false)

    override fun changed(info: InfoView) {
        this.info.value = info
        val percent = info.cpu ?: return
        val now = SystemClock.elapsedRealtime()
        past.update { old -> old.filter { now - it.at <= SPAN_MS } + CpuSample(now, percent.toInt()) }
    }

    override fun unsupported() {
        none.value = true
    }
}

/** 核心推来的各个会话的占用（在 Rust 的线程上写）。 */
internal class UsesFeed : UsesListener {
    val uses = MutableStateFlow<HostUses?>(null)

    override fun changed(uses: HostUses) {
        this.uses.value = uses
    }
}

/** 读一台主机的占用：[on] 且 App 在前台时读着，离开就停。[more] 变了重新读，读到的留着。 */
@Composable
internal fun rememberLoad(host: String, on: Boolean, more: Boolean = false, start: (LoadFeed) -> LoadWatch): LoadFeed {
    val feed = remember(host) { LoadFeed() }
    Watching(feed, on, more, start)
    return feed
}

/** 读各个会话的占用，同 [rememberLoad]。 */
@Composable
internal fun rememberUses(host: String, on: Boolean, start: (UsesFeed) -> LoadWatch): UsesFeed {
    val feed = remember(host) { UsesFeed() }
    Watching(feed, on, false, start)
    return feed
}

@Composable
private fun <T> Watching(feed: T, on: Boolean, more: Boolean, start: (T) -> LoadWatch) {
    val owner = LocalLifecycleOwner.current
    LaunchedEffect(feed, on, more) {
        if (!on) return@LaunchedEffect
        owner.lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            val watch = start(feed)
            try {
                awaitCancellation()
            } finally {
                watch.stop()
            }
        }
    }
}

private fun per(part: UInt?) = if (part == null) "—" else "$part%"

/** CPU、内存、用得最满的那个分区，一排三格；点了看全部。 */
@Composable
internal fun LoadCard(feed: LoadFeed, onClick: () -> Unit) {
    val info by feed.info.collectAsState()
    Row(
        Modifier.fillMaxWidth().rowTap(onClick = onClick).padding(start = EDGE, end = EDGE, top = 8.dp, bottom = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(18.dp),
    ) {
        LoadCell("CPU", info?.cpu, false, kuai.cpu, Modifier.weight(1f))
        LoadCell(stringResource(R.string.memory), info?.mem?.percent, info?.mem?.high == true, kuai.mem, Modifier.weight(1f))
        LoadCell(stringResource(R.string.disk), info?.disk?.percent, info?.disk?.high == true, kuai.disk, Modifier.weight(1f))
        Ico(R.drawable.ic_chevron_right, kuai.dim, size = 16.dp)
    }
}

@Composable
private fun LoadCell(label: String, part: UInt?, high: Boolean, color: Color, modifier: Modifier) {
    val p = kuai
    Column(modifier) {
        Text(label, color = p.mute, fontSize = 14.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
        Text(
            per(part),
            color = if (high) p.wait else p.fg,
            fontSize = 18.sp,
            fontWeight = FontWeight.SemiBold,
            maxLines = 1,
            style = TABULAR,
            modifier = Modifier.padding(bottom = 6.dp),
        )
        UsedBar(part?.toInt(), if (high) p.wdot else color)
    }
}

/** 主机页上的占用：各项一项一行，点了看全部；网速、平均负载、会话占用（[uses]，旧版主机没有）、占用最多的进程。 */
@Composable
internal fun HostLoads(feed: LoadFeed, uses: (@Composable () -> Unit)?, onMore: () -> Unit) {
    val p = kuai
    val latest by feed.info.collectAsState()
    val info = latest
    var byMemory by rememberSaveable { mutableStateOf(false) }
    Column(Modifier.fillMaxWidth().rowTap(onClick = onMore).padding(horizontal = EDGE, vertical = 6.dp)) { LoadLines(info) }
    RowItem(stringResource(R.string.network)) {
        Rate(R.drawable.ic_arrow_down_to_line, stringResource(R.string.net_down), info?.down)
        Rate(R.drawable.ic_arrow_up_from_line, stringResource(R.string.net_up), info?.up, Modifier.padding(start = 6.dp))
    }
    // Windows 上没有
    if (info != null && info.load.isNotEmpty()) {
        RowItem(stringResource(R.string.load_average)) {
            Text(info.load.joinToString("   "), color = p.mute, fontSize = 14.sp, lineHeight = 20.sp, maxLines = 1, style = TABULAR)
        }
    }
    uses?.invoke()
    Processes(info, byMemory) { byMemory = it }
}

/** 「概览」（SSH 主机是「负载」）：[feed] 的全部。 */
@Composable
internal fun LoadScreen(title: String, host: String, connected: Boolean, feed: LoadFeed, uses: (@Composable () -> Unit)? = null, onBack: () -> Unit) {
    BackHandler(onBack = onBack)
    val p = kuai
    val latest by feed.info.collectAsState()
    val past by feed.past.collectAsState()
    val info = latest
    var byMemory by rememberSaveable { mutableStateOf(false) }
    // 回到前台要先重连一下：断开 3 秒以上才写「主机未连接」，之前留着读到的
    var off by remember { mutableStateOf(!connected) }
    LaunchedEffect(connected) {
        if (!connected) delay(3_000)
        off = !connected
    }
    Page(head = { TopBar(title, onBack, sub = host) }) { pad ->
        Rolling(pad) {
            if (off) return@Rolling Empty(R.drawable.ic_cloud_off, stringResource(R.string.host_not_connected))
            Column {
                Column(Modifier.padding(start = EDGE, end = EDGE, top = 4.dp, bottom = 12.dp)) {
                    // 系统、内核、架构一行，主机名、已运行多久一行
                    val lines = info?.system?.chunked(3)?.map { it.joinToString(" · ") } ?: listOf(stringResource(R.string.reading))
                    lines.forEach { Text(it, color = p.mute, fontSize = 14.5.sp, lineHeight = 23.sp) }
                    // 读到了多半是两行：先占着
                    if (info == null) Text("", fontSize = 14.5.sp, lineHeight = 23.sp)
                }
                Cpu(info, past)
                SectionLabel(stringResource(R.string.memory))
                MeterRow(stringResource(R.string.used), info?.mem, kuai.mem)
                info?.swap?.let { MeterRow(it.name, it, kuai.mem) }
                uses?.invoke()
                if (info == null || info.disks.isNotEmpty()) {
                    SectionLabel(stringResource(R.string.disk))
                    if (info == null) MeterRow("", null, kuai.disk)
                    info?.disks?.forEach { MeterRow(it.name, it, kuai.disk, mono = true) }
                }
                SectionLabel(stringResource(R.string.network))
                Row(Modifier.fillMaxWidth().heightIn(min = 40.dp).padding(horizontal = EDGE), verticalAlignment = Alignment.CenterVertically) {
                    Rate(R.drawable.ic_arrow_down_to_line, stringResource(R.string.net_down), info?.down, Modifier.weight(1f))
                    Rate(R.drawable.ic_arrow_up_from_line, stringResource(R.string.net_up), info?.up, Modifier.weight(1f))
                }
                info?.gpus?.forEach { gpu ->
                    SectionLabel(stringResource(R.string.gpu), listOf(gpu.name, gpu.temp).filter { it.isNotEmpty() }.joinToString(" · "))
                    MeterRow(stringResource(R.string.gpu_busy), Meter("", gpu.percent, "", "", "", false), kuai.gpu)
                    MeterRow(gpu.mem.name, gpu.mem, kuai.gpu)
                }
                Processes(info, byMemory) { byMemory = it }
            }
        }
    }
}

/**
 * 会话占用：内存条、占内存多的会话在前，最多 [most] 个，多的点「全部」（[onMore]）去看。点了打开会话，闲着的能马上休眠。
 * 主机页上没有会话的不列：下面就是连接和开关。
 */
@Composable
internal fun SessionUses(core: Core, host: String, feed: UsesFeed, most: Int, onMore: () -> Unit, onOpen: (String) -> Unit) {
    val p = kuai
    val scope = rememberCoroutineScope()
    var error by remember { mutableStateOf<String?>(null) }
    val latest by feed.uses.collectAsState()
    val sessions = latest?.sessions.orEmpty()
    // 还没读到时先占着：不然翻到下面以后它才从上面冒出来
    if (latest != null && sessions.isEmpty() && most < Int.MAX_VALUE) return
    SectionLabel(stringResource(R.string.session_usage)) {
        if (sessions.size > most) TextLink(stringResource(R.string.all_count, sessions.size), onClick = onMore)
    }
    val colors = listOf(p.pri, p.fg.copy(alpha = 0.34f), p.rail)
    Column(Modifier.padding(start = EDGE, end = EDGE, top = 8.dp, bottom = 8.dp)) {
        val split = latest?.split.orEmpty()
        Canvas(Modifier.fillMaxWidth().height(8.dp).clip(RoundedCornerShape(4.dp))) {
            if (split.isEmpty()) drawRect(p.rail)
            var x = 0f
            split.zip(colors).forEach { (one, color) ->
                drawRect(color, Offset(x, 0f), Size(size.width * one.part, size.height))
                x += size.width * one.part
            }
        }
        FlowRow(Modifier.padding(top = 8.dp).heightIn(min = 20.dp), horizontalArrangement = Arrangement.spacedBy(16.dp)) {
            split.zip(colors).forEach { (one, color) ->
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Canvas(Modifier.size(8.dp)) { drawRoundRect(color, cornerRadius = CornerRadius(2.5.dp.toPx())) }
                    Text("${one.name} ${one.size}", color = p.mute, fontSize = 13.5.sp, lineHeight = 20.sp, maxLines = 1, style = TABULAR)
                }
            }
        }
    }
    if (latest != null && sessions.isEmpty()) {
        Text(stringResource(R.string.no_open_sessions), color = p.mute, fontSize = 14.5.sp, modifier = Modifier.padding(horizontal = EDGE, vertical = 8.dp))
    }
    val shown = sessions.take(most)
    shown.forEach { row ->
        val tag = row.one.tag
        RowItem(
            tag.title,
            sub = listOf(tag.state, tag.place).filter { it.isNotEmpty() }.joinToString(" · "),
            subColor = if (tag.ask) p.wait else null,
            lead = { ToolIco(row.tool, 20.dp) },
            onClick = { onOpen(tag.term) },
        ) {
            Column(horizontalAlignment = Alignment.End) {
                Text(row.one.mem, color = p.fg, fontSize = 15.sp, lineHeight = 21.sp, maxLines = 1, style = TABULAR)
                Text("CPU ${row.one.cpu}", color = p.mute, fontSize = 13.sp, lineHeight = 18.sp, maxLines = 1, style = TABULAR)
            }
            // 有一行能休眠，别的行也空着这么宽：数字对齐
            if (shown.any { it.one.tag.sleep }) Box(Modifier.size(36.dp, 40.dp), contentAlignment = Alignment.CenterEnd) {
                if (tag.sleep) BarButton(R.drawable.ic_moon, stringResource(R.string.sleep_now)) {
                    error = null
                    scope.launch { call { core.sleepSession(host, tag.term) }.onFailure { error = it.reason() } }
                }
            }
        }
    }
    ErrorLine(error)
}

/** CPU 一块：型号、占用、最近 5 分钟的曲线、平均负载（Windows 上没有）。 */
@Composable
private fun Cpu(info: InfoView?, past: List<CpuSample>) {
    val p = kuai
    Column(Modifier.padding(start = EDGE, end = EDGE, top = 10.dp, bottom = 9.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text("CPU", color = p.fg, modifier = Modifier.weight(1f))
            Text(per(info?.cpu), color = p.fg, fontSize = 20.sp, fontWeight = FontWeight.SemiBold, style = TABULAR)
        }
        Text(info?.cpuModel ?: "", color = p.mute, fontSize = 13.5.sp, lineHeight = 19.sp)
        Curve(past)
        if (info?.load?.isNotEmpty() == true) {
            Row(Modifier.fillMaxWidth().heightIn(min = 30.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(stringResource(R.string.load_average), color = p.mute, fontSize = 14.sp, modifier = Modifier.weight(1f))
                info.load.forEach {
                    Text(it, color = p.fg, fontSize = 14.sp, textAlign = TextAlign.End, maxLines = 1, style = TABULAR, modifier = Modifier.widthIn(min = 50.dp))
                }
            }
        }
    }
}

/** 最近 5 分钟的 CPU 占用，右边是现在，横轴照收到的时刻。 */
@Composable
private fun Curve(past: List<CpuSample>) {
    val p = kuai
    val label = stringResource(R.string.cpu_curve)
    Canvas(Modifier.padding(top = 10.dp, bottom = 6.dp).fillMaxWidth().height(84.dp).semantics { contentDescription = label }) {
        val end = past.lastOrNull()?.at ?: 0L
        fun at(one: CpuSample) = Offset(size.width * (1f - (end - one.at).toFloat() / SPAN_MS), size.height * (1f - one.percent.coerceIn(0, 100) / 100f))
        var from = 0
        for (i in past.indices) {
            val last = i == past.lastIndex || past[i + 1].at - past[i].at > GAP_MS
            if (!last) continue
            val run = past.subList(from, i + 1).map(::at)
            from = i + 1
            if (run.size < 2) continue
            val line = Path().apply {
                moveTo(run[0].x, run[0].y)
                run.drop(1).forEach { lineTo(it.x, it.y) }
            }
            val area = Path().apply {
                addPath(line)
                lineTo(run.last().x, size.height)
                lineTo(run[0].x, size.height)
                close()
            }
            drawPath(area, p.cpu.copy(alpha = 0.13f))
            drawPath(line, p.cpu, style = Stroke(1.5.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round))
        }
        drawLine(p.line, Offset(0f, size.height), Offset(size.width, size.height), 1.dp.toPx())
    }
}

/** 一行用量：名称、用了多少、百分比，下面一条横条。 */
@Composable
private fun MeterRow(name: String, meter: Meter?, color: Color, mono: Boolean = false) {
    val p = kuai
    val high = meter?.high == true
    Column(Modifier.padding(start = EDGE, end = EDGE, top = 8.dp, bottom = 11.dp)) {
        Row(Modifier.padding(bottom = 7.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Text(
                name,
                color = p.fg,
                fontSize = if (mono) 14.sp else 15.5.sp,
                fontFamily = if (mono) FontFamily.Monospace else null,
                modifier = Modifier.weight(1f).alignByBaseline(),
            )
            Text(
                meter?.size ?: "",
                color = if (high) p.wait else p.mute,
                fontSize = 13.5.sp,
                maxLines = 1,
                style = TABULAR,
                modifier = Modifier.alignByBaseline(),
            )
            Text(
                per(meter?.percent),
                color = if (high) p.wait else p.fg,
                fontSize = 15.5.sp,
                textAlign = TextAlign.End,
                maxLines = 1,
                style = TABULAR,
                modifier = Modifier.widthIn(min = 40.dp).alignByBaseline(),
            )
        }
        UsedBar(meter?.percent?.toInt(), if (high) p.wdot else color)
    }
}

/** 网速：一个方向。 */
@Composable
private fun Rate(icon: Int, label: String, rate: String?, modifier: Modifier = Modifier) {
    val p = kuai
    Row(
        modifier.semantics { contentDescription = label },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Ico(icon, p.mute, size = 16.dp)
        Text(rate?.ifEmpty { null } ?: "—", color = p.mute, fontSize = 14.sp, lineHeight = 20.sp, maxLines = 1, style = TABULAR)
    }
}

@Composable
private fun Processes(info: InfoView?, byMemory: Boolean, onPick: (Boolean) -> Unit) {
    val p = kuai
    SectionLabel(stringResource(R.string.top_processes)) {
        Segments(listOf("CPU", stringResource(R.string.memory)), if (byMemory) 1 else 0, small = true) { onPick(it == 1) }
    }
    Column(Modifier.padding(horizontal = EDGE, vertical = 6.dp)) {
        val rows: List<ProcessView?> = info?.let { if (byMemory) it.byMem else it.byCpu }?.ifEmpty { null } ?: List(TOP) { null }
        rows.forEach { row ->
            Row(Modifier.fillMaxWidth().heightIn(min = 32.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(row?.name ?: "", color = p.fg, fontSize = 14.sp, fontFamily = FontFamily.Monospace, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                listOf(row?.cpu to !byMemory, row?.mem to byMemory).forEach { (text, on) ->
                    Text(
                        text ?: "",
                        color = if (on) p.fg else p.mute,
                        fontSize = 14.5.sp,
                        textAlign = TextAlign.End,
                        maxLines = 1,
                        style = TABULAR,
                        modifier = Modifier.widthIn(min = 76.dp),
                    )
                }
            }
        }
    }
}
