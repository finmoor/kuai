package io.github.finmoor.kuai.ui

import android.os.SystemClock
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.LoadListener
import io.github.finmoor.kuai.core.LoadWatch
import io.github.finmoor.kuai.front.InfoView
import io.github.finmoor.kuai.front.Meter
import io.github.finmoor.kuai.front.ProcessView
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update

// 主机信息：主机页的一组占用、「概览」，SSH 主机详情里的「负载」。写成什么字、哪里换颜色由核心定
// （crates/fr-front 的 system）。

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

/** 读一台主机的占用：[on] 且 App 在前台时读着，离开就停。[more] 变了重新读，读到的留着。 */
@Composable
internal fun rememberLoad(host: String, on: Boolean, more: Boolean = false, start: (LoadFeed) -> LoadWatch): LoadFeed {
    val feed = remember(host) { LoadFeed() }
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
    return feed
}

private fun per(part: UInt?) = if (part == null) "—" else "$part%"

/** 一条横条：用了 [part] 份。 */
@Composable
private fun Bar(part: UInt?, high: Boolean, height: Dp = 5.dp) {
    val p = kuai
    val shape = RoundedCornerShape(3.dp)
    Box(Modifier.fillMaxWidth().height(height).clip(shape).background(p.mute.copy(alpha = 0.2f))) {
        val share = (part?.toInt() ?: 0).coerceIn(0, 100) / 100f
        Box(Modifier.fillMaxWidth(share).fillMaxHeight().background(if (high) p.wait else p.acc, shape))
    }
}

/** CPU、内存、用得最满的那个分区，一排三格；点了看全部。 */
@Composable
internal fun LoadCard(feed: LoadFeed, onClick: () -> Unit) {
    val info by feed.info.collectAsState()
    Row(
        Modifier.fillMaxWidth().clickable(onClick = onClick).padding(start = 16.dp, end = 10.dp, top = 11.dp, bottom = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(18.dp),
    ) {
        LoadCell("CPU", info?.cpu, false, Modifier.weight(1f))
        LoadCell(stringResource(R.string.memory), info?.mem?.percent, info?.mem?.high == true, Modifier.weight(1f))
        LoadCell(stringResource(R.string.disk), info?.disk?.percent, info?.disk?.high == true, Modifier.weight(1f))
        Ico(R.drawable.ic_chevron_right, kuai.mute, size = 18.dp)
    }
}

@Composable
private fun LoadCell(label: String, part: UInt?, high: Boolean, modifier: Modifier) {
    val p = kuai
    Column(modifier) {
        Text(label, color = p.mute, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
        Text(
            per(part),
            color = if (high) p.waitText else p.fg,
            fontSize = 18.sp,
            fontWeight = FontWeight.SemiBold,
            maxLines = 1,
            style = TABULAR,
            modifier = Modifier.padding(bottom = 6.dp),
        )
        Bar(part, high, 4.dp)
    }
}

/** 「概览」（SSH 主机是「负载」）：[feed] 的全部。 */
@Composable
internal fun LoadScreen(title: String, host: String, connected: Boolean, feed: LoadFeed, onBack: () -> Unit) {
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
    Column(Modifier.fillMaxSize().background(p.bg).statusBarsPadding()) {
        TopBar(title, onBack, sub = host)
        if (off) {
            Empty(R.drawable.ic_cloud_off, stringResource(R.string.host_not_connected))
            return@Column
        }
        Column(Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState())) {
            Column(Modifier.wide()) {
                Column(Modifier.padding(start = 20.dp, end = 20.dp, top = 4.dp, bottom = 12.dp)) {
                    // 系统、内核、架构一行，主机名、已运行多久一行
                    val lines = info?.system?.chunked(3)?.map { it.joinToString(" · ") } ?: listOf(stringResource(R.string.reading))
                    lines.forEach { Text(it, color = p.mute, fontSize = 13.sp, lineHeight = 19.sp) }
                    // 读到了多半是两行：先占着
                    if (info == null) Text("", fontSize = 13.sp, lineHeight = 19.sp)
                }
                Group { Cpu(info, past) }
                SectionLabel(stringResource(R.string.memory))
                Group {
                    MeterRow(stringResource(R.string.used), info?.mem)
                    info?.swap?.let { MeterRow(it.name, it) }
                }
                if (info == null || info.disks.isNotEmpty()) {
                    SectionLabel(stringResource(R.string.disk))
                    Group {
                        if (info == null) MeterRow("", null)
                        info?.disks?.forEach { MeterRow(it.name, it, mono = true) }
                    }
                }
                SectionLabel(stringResource(R.string.network))
                Group {
                    Row(Modifier.fillMaxWidth().heightIn(min = 50.dp).padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
                        Rate(R.drawable.ic_arrow_down_to_line, stringResource(R.string.net_down), info?.down, Modifier.weight(1f))
                        Rate(R.drawable.ic_arrow_up_from_line, stringResource(R.string.net_up), info?.up, Modifier.weight(1f))
                    }
                }
                info?.gpus?.forEach { gpu ->
                    SectionLabel(stringResource(R.string.gpu), listOf(gpu.name, gpu.temp).filter { it.isNotEmpty() }.joinToString(" · "))
                    Group {
                        MeterRow(stringResource(R.string.gpu_busy), Meter("", gpu.percent, "", "", false))
                        MeterRow(gpu.mem.name, gpu.mem)
                    }
                }
                Processes(info, byMemory) { byMemory = it }
                Spacer(Modifier.height(24.dp).navigationBarsPadding())
            }
        }
    }
}

/** CPU 一块：型号、占用、最近 5 分钟的曲线、平均负载（Windows 上没有）。 */
@Composable
private fun Cpu(info: InfoView?, past: List<CpuSample>) {
    val p = kuai
    Column(Modifier.padding(start = 16.dp, end = 16.dp, top = 13.dp, bottom = 9.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text("CPU", color = p.fg, fontSize = 15.5.sp, fontWeight = FontWeight.Medium, modifier = Modifier.weight(1f))
            Text(per(info?.cpu), color = p.fg, fontSize = 20.sp, fontWeight = FontWeight.SemiBold, style = TABULAR)
        }
        Text(info?.cpuModel ?: "", color = p.mute, fontSize = 13.sp, lineHeight = 18.sp)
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
            drawPath(area, p.acc.copy(alpha = 0.13f))
            drawPath(line, p.acc, style = Stroke(1.5.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round))
        }
        drawLine(p.line, Offset(0f, size.height), Offset(size.width, size.height), 1.dp.toPx())
    }
}

/** 一行用量：名称、用了多少、百分比，下面一条横条。 */
@Composable
private fun MeterRow(name: String, meter: Meter?, mono: Boolean = false) {
    val p = kuai
    val high = meter?.high == true
    Column(Modifier.padding(start = 16.dp, end = 16.dp, top = 11.dp, bottom = 13.dp)) {
        Row(Modifier.padding(bottom = 7.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Text(
                name,
                color = p.fg,
                fontSize = if (mono) 14.sp else 15.sp,
                fontFamily = if (mono) FontFamily.Monospace else null,
                modifier = Modifier.weight(1f).alignByBaseline(),
            )
            Text(
                meter?.size ?: "",
                color = if (high) p.waitText else p.mute,
                fontSize = 13.sp,
                maxLines = 1,
                style = TABULAR,
                modifier = Modifier.alignByBaseline(),
            )
            Text(
                per(meter?.percent),
                color = if (high) p.waitText else p.fg,
                fontSize = 15.sp,
                fontWeight = FontWeight.Medium,
                textAlign = TextAlign.End,
                maxLines = 1,
                style = TABULAR,
                modifier = Modifier.widthIn(min = 40.dp).alignByBaseline(),
            )
        }
        Bar(meter?.percent, high)
    }
}

/** 网速：一个方向。 */
@Composable
private fun Rate(icon: Int, label: String, rate: String?, modifier: Modifier) {
    val p = kuai
    Row(
        modifier.semantics { contentDescription = label },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Ico(icon, p.mute, size = 16.dp)
        Text(rate?.ifEmpty { null } ?: "—", color = p.fg, fontSize = 15.sp, maxLines = 1, style = TABULAR)
    }
}

@Composable
private fun Processes(info: InfoView?, byMemory: Boolean, onPick: (Boolean) -> Unit) {
    val p = kuai
    Row(
        Modifier.fillMaxWidth().padding(start = 20.dp, end = 16.dp, top = 14.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(stringResource(R.string.top_processes), color = p.mute, fontSize = 13.sp, fontWeight = FontWeight.Medium, modifier = Modifier.weight(1f))
        Row(Modifier.background(p.track, RoundedCornerShape(10.dp)).padding(2.dp)) {
            listOf(false to "CPU", true to stringResource(R.string.memory)).forEach { (memory, text) ->
                val on = byMemory == memory
                Box(
                    Modifier
                        .heightIn(min = 30.dp)
                        .clip(RoundedCornerShape(8.dp))
                        .background(if (on) p.raised else Color.Transparent)
                        .selectable(selected = on, role = Role.RadioButton) { onPick(memory) }
                        .padding(horizontal = 13.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(text, color = if (on) p.fg else p.mute, fontSize = 13.sp)
                }
            }
        }
    }
    Group {
        Column(Modifier.padding(horizontal = 16.dp, vertical = 6.dp)) {
            val rows: List<ProcessView?> = info?.let { if (byMemory) it.byMem else it.byCpu }?.ifEmpty { null } ?: List(TOP) { null }
            rows.forEach { row ->
                Row(Modifier.fillMaxWidth().heightIn(min = 40.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(row?.name ?: "", color = p.fg, fontSize = 14.5.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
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
}
