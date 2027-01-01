package io.github.finmoor.kuai.ui

import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.Kuai
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.ZoneRow
import io.github.finmoor.kuai.core.zoneChoices
import io.github.finmoor.kuai.core.zoneLabel
import io.github.finmoor.kuai.core.zoneOffset
import io.github.finmoor.kuai.core.zoneSystem
import kotlinx.coroutines.delay
import java.time.Instant
import java.time.LocalDate
import java.time.OffsetDateTime
import java.time.ZoneOffset
import java.time.format.DateTimeFormatter

// 时区：界面上的时间按「我的时区」写（设置里选的，默认跟随系统），主机的不一样时附上主机的。换算在核心里
// （crates/fr-core 的 zone.rs）。

private fun nowSecs() = System.currentTimeMillis() / 1000

/** 1970 年以来第 [secs] 秒那一刻，我这里是几点。 */
internal fun wallAt(secs: ULong): OffsetDateTime =
    Instant.ofEpochSecond(secs.toLong()).atOffset(ZoneOffset.ofTotalSeconds(zoneOffset(secs.toLong()) * 60))

/** 我这里今天是哪天。 */
internal fun today(): LocalDate = wallAt(nowSecs().toULong()).toLocalDate()

/** 我的时区现在比 UTC 快几分钟。 */
internal fun zoneMinutes(): Int = zoneOffset(nowSecs())

/** 时刻写短（[whenText]），主机 [host] 那时的钟不一样时附上：「昨天 22:34 · 主机 06:34」。 */
@Composable
internal fun bothText(core: Core, host: String, secs: ULong): String {
    val said = remember(host, secs) { core.hostSaid(host, secs.toLong()) }
    return listOf(whenText(secs), said).filter { it.isNotEmpty() }.joinToString(" · ")
}

/** 写全的时间（年月日、时分），主机 [host] 那时的钟不一样时附上。 */
@Composable
internal fun fullText(core: Core, host: String, secs: ULong): String {
    val said = remember(host, secs) { core.hostSaid(host, secs.toLong()) }
    val full = wallAt(secs).format(DateTimeFormatter.ofPattern("yyyy-MM-dd HH:mm"))
    return listOf(full, said).filter { it.isNotEmpty() }.joinToString(" · ")
}

/** 主机页的「时间」：我这里和主机上现在几点；时区一样的不写。 */
@Composable
internal fun HostTime(core: Core, host: String) {
    var said by remember(host) { mutableStateOf(core.nowText(host)) }
    LaunchedEffect(host) {
        while (true) {
            said = core.nowText(host)
            delay(60_000 - System.currentTimeMillis() % 60_000 + 20)
        }
    }
    if (said.isEmpty()) return
    RowItem(stringResource(R.string.task_when)) {
        Text(said, color = kuai.mute, fontSize = 14.sp, lineHeight = 20.sp, style = TextStyle(fontFeatureSettings = "tnum"))
    }
}

/** 设置 → 显示 → 时区：点开选，能搜。 */
@Composable
internal fun ZoneSetting(app: Kuai) {
    val zone by app.zone.collectAsState()
    var picking by remember { mutableStateOf(false) }
    val value = if (zone.isEmpty()) stringResource(R.string.follow_system) else remember(zone) { zoneLabel(zone) }
    ValueRow(stringResource(R.string.time_zone), value, sub = stringResource(R.string.time_zone_sub)) { picking = true }
    if (!picking) return
    var query by remember { mutableStateOf("") }
    val found = remember(query) { zoneChoices(query) }
    val system = remember { zoneSystem() }
    val pick = { name: String ->
        picking = false
        app.setZone(name)
    }
    Sheet({ picking = false }, stringResource(R.string.time_zone), steady = true) {
        SearchField(query, stringResource(R.string.zone_search), onDone = { found.firstOrNull()?.let { pick(it.name) } }) { query = it }
        LazyColumn(Modifier.fillMaxWidth().height(460.dp)) {
            if (query.isBlank()) {
                item("system") { ZoneLine(system, zone.isEmpty()) { pick("") } }
                item("line") { MenuSep() }
            }
            if (found.isEmpty()) item("none") { Lead(stringResource(R.string.zone_none)) }
            items(found, key = { it.name }) { row -> ZoneLine(row, zone == row.name) { pick(row.name) } }
        }
    }
}

/** 一个时区：城市，下面是时区名和时差，右边是现在几点。 */
@Composable
private fun ZoneLine(row: ZoneRow, on: Boolean, onClick: () -> Unit) =
    PickLine(row.city, on = on, sub = listOf(row.note, row.offset).filter { it.isNotEmpty() }.joinToString(" · "), trail = { Tail(row.time) }, onClick = onClick)
