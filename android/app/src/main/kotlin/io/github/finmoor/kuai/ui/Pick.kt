package io.github.finmoor.kuai.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.triStateToggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.state.ToggleableState
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.ModelChoices
import io.github.finmoor.kuai.core.aiLook
import io.github.finmoor.kuai.core.aiSettle
import io.github.finmoor.kuai.core.effortName
import io.github.finmoor.kuai.core.pickFlip
import io.github.finmoor.kuai.core.pickShown
import io.github.finmoor.kuai.core.pickTally
import io.github.finmoor.kuai.front.AiLevel
import io.github.finmoor.kuai.front.AiNow
import io.github.finmoor.kuai.front.AiRule
import io.github.finmoor.kuai.front.AiSeat
import io.github.finmoor.kuai.front.PickOffer
import io.github.finmoor.kuai.front.Tool

// 选预设、模型、思考深度、速度（对话、新建会话、整理记忆用的是同一个），选项目（仓库、使用范围）。列什么、换了以后退到哪一
// 档、按钮上写什么由核心算（fr-front 的 pick.rs），各处只交代从哪读模型、按哪种规矩。都放在底部弹层里（[PickSheet]）。

/** 新建会话；正开着的对话。 */
internal val NEW_RULE = AiRule(usual = true, custom = false, effort = "")
internal val TALK_RULE = AiRule(usual = false, custom = false, effort = "")

// ---------------- 从哪读模型 ----------------

/** [source] 原样交给核心：没读到时是内置的几个，没有模型可选的是空的。 */
internal sealed class Models(val source: String) {
    data object None : Models("")
    class Loading(source: String) : Models(source)
    class Failed(source: String, val why: String) : Models(source)
    class Ready(source: String, val got: ModelChoices) : Models(source)
}

/** 读一家的模型：[key] 变了重新读，空的不读；主机给的是存着的，先照它列，等重问完换上。[round] 变了不用存着的。[known]：没
 * 读到时列的。 */
@Composable
internal fun rememberModels(key: Any?, live: Boolean, round: Int, known: () -> String = { "" }, ask: (refresh: Boolean, wait: Boolean) -> ModelChoices): Models {
    val models = remember(key) { mutableStateOf(if (key == null) Models.None else Models.Loading(known())) }
    val read = remember(key) { intArrayOf(round) }
    LaunchedEffect(key, live, round) {
        // 断开又连上：读到了的不重读
        if (key == null || (models.value is Models.Ready && read[0] == round)) return@LaunchedEffect
        val refresh = read[0] != round
        read[0] = round
        val source = models.value.source
        models.value = Models.Loading(source)
        val first = call { ask(refresh, false) }
        models.value = first.fold({ Models.Ready(it.source, it) }, { Models.Failed(source, it.reason()) })
        if (first.getOrNull()?.stale == true) call { ask(false, true) }.onSuccess { models.value = Models.Ready(it.source, it) }
    }
    return models.value
}

/** 换了一家、换了模型、读到列表以后真正选着的：没有的模型回到「默认」，思考深度、速度退到有的一档。还没读到的不动。 */
internal fun settled(models: Models, rule: AiRule, now: AiNow): AiNow = if (models is Models.Ready) aiSettle(models.source, rule, now) else now

/** 按钮上写的：模型和思考深度；没有模型可选的写预设的名称。 */
@Composable
internal fun aiText(seat: AiSeat?, models: Models, rule: AiRule, now: AiNow): String {
    val short = remember(models, rule, now) { if (models is Models.Ready) aiLook(models.source, rule, now, "").short else "" }
    if (short.isNotEmpty()) return short
    if (models is Models.None || models is Models.Ready) return seat?.name.orEmpty()
    // 还没读到列表：照选着的写
    return listOf(now.model.ifEmpty { stringResource(R.string.default_model) }, if (now.effort.isEmpty()) "" else effortName(now.effort)).filter { it.isNotEmpty() }.joinToString(" · ")
}

// ---------------- 选模型 ----------------

/** 一个预设的图标：程序的标志；给预设挑过颜色的照挑的。 */
@Composable
internal fun SeatIco(seat: AiSeat, size: Dp) {
    val tool = when {
        seat.program.isNotEmpty() -> Tool.Program(seat.program)
        seat.id.isEmpty() -> Tool.Shell
        else -> Tool.Command
    }
    ToolIco(tool, size, color = pickedHue(seat.color))
}

/** 弹层里的几节：第一排是预设，下面是选着的那一家的模型、思考深度、速度。选了不关，常几样一起选。[now] 是 [settled] 过的。
 * [note]：第一排下面的一句；[foot]：最下面的。 */
@Composable
internal fun ColumnScope.AiPanel(
    seats: List<AiSeat>,
    now: AiNow,
    models: Models,
    rule: AiRule,
    enabled: Boolean = true,
    note: (@Composable () -> Unit)? = null,
    onSeat: (String) -> Unit,
    onPick: (AiNow) -> Unit,
    onReload: () -> Unit,
    foot: (@Composable () -> Unit)? = null,
) {
    // 点了选不了的：写为什么
    var why by remember { mutableStateOf("") }
    // 横屏放不下几节：整个滚
    val low = isLandscape()
    Column(Modifier.weight(1f, fill = false).then(if (low) Modifier.verticalScroll(rememberScrollState()) else Modifier)) {
        if (seats.isNotEmpty()) {
            val items = seats.map { one -> StripItem(one.id, one.name, off = one.why.isNotEmpty() || !enabled) { SeatIco(one, 21.dp) } }
            SlideStrip(items, now.seat, stringResource(R.string.preset_label), Modifier.padding(start = 14.dp, end = 14.dp, bottom = 4.dp)) { id ->
                why = seats.firstOrNull { it.id == id }?.why.orEmpty()
                if (why.isEmpty() && enabled) onSeat(id)
            }
        }
        if (why.isNotEmpty()) Lead(why, color = kuai.wait)
        note?.invoke()
        if (models !is Models.None) {
            Turned(seats.indexOfFirst { it.id == now.seat }, if (low) Modifier else Modifier.weight(1f, fill = false)) {
                Sections(models, now, rule, enabled, low, onPick, onReload)
            }
        }
        if (low) foot?.invoke()
    }
    if (!low) foot?.invoke()
}

@Composable
private fun ColumnScope.Sections(models: Models, now: AiNow, rule: AiRule, enabled: Boolean, low: Boolean, onPick: (AiNow) -> Unit, onReload: () -> Unit) {
    var query by remember { mutableStateOf("") }
    val look = remember(models.source, now, rule, query) { aiLook(models.source, rule, now, query) }
    if (!look.models) {
        // 连内置的都没有：只写读得怎样
        return Unread(models, onReload)
    }
    val p = kuai
    SectionLabel(stringResource(R.string.model), first = true)
    if (look.search) SearchField(query, look.searchHint) { query = it }
    // 选着的露出来；换了列表重来
    val list = remember(models) { LazyListState(maxOf(0, look.rows.indexOfFirst { it.on } - 1)) }
    LazyColumn((if (low) Modifier else Modifier.weight(1f, fill = false)).heightIn(max = 300.dp), list) {
        look.rows.forEachIndexed { at, row ->
            item(key = "m:" + row.id) {
                Column {
                    if (row.group.isNotEmpty() && row.group != look.rows.getOrNull(at - 1)?.group) {
                        Text(row.group, color = p.dim, fontSize = 13.sp, lineHeight = 18.sp, modifier = Modifier.padding(start = EDGE, end = EDGE, top = 6.dp, bottom = 2.dp))
                    }
                    PickLine(row.name, on = row.on, sub = row.detail, enabled = enabled) {
                        onPick(now.copy(model = row.id))
                        query = ""
                    }
                }
            }
        }
        if (look.custom.isNotEmpty()) {
            item(key = "~custom") {
                PickLine(look.custom, on = false, enabled = enabled) {
                    onPick(now.copy(model = query.trim()))
                    query = ""
                }
            }
        }
        if (models is Models.Ready && look.empty.isNotEmpty()) item(key = "~empty") { Lead(look.empty, Modifier.padding(top = 8.dp)) }
        if (models !is Models.Ready) item(key = "~unread") { Unread(models, onReload) }
    }
    if (models is Models.Ready || look.efforts.isNotEmpty()) {
        SectionLabel(stringResource(R.string.effort), first = true) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (look.effortBack) TextLink(stringResource(R.string.by_default), enabled = enabled) { onPick(now.copy(effort = "")) }
                Text(look.effort, color = p.fg, fontSize = 14.sp, lineHeight = 20.sp, maxLines = 1)
            }
        }
        if (look.efforts.isNotEmpty()) Scale(look.efforts, look.effortAt, enabled) { onPick(now.copy(effort = it)) }
    }
    if (look.tiers.isNotEmpty()) {
        Row(Modifier.fillMaxWidth().padding(start = EDGE, end = 18.dp, top = 8.dp, bottom = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(stringResource(R.string.speed), color = p.mute, fontSize = 14.sp, fontWeight = FontWeight.Medium, modifier = Modifier.weight(1f))
            Segments(look.tiers.map { it.name }, look.tiers.indexOfFirst { it.id == look.tier }, small = true, enabled = { enabled && look.tiers[it].usable }) {
                onPick(now.copy(tier = look.tiers[it].id))
            }
        }
    }
}

/** 模型列表还没读到：在读，或者原因、能重试。 */
@Composable
internal fun Unread(models: Models, onReload: () -> Unit) {
    when (models) {
        is Models.Loading -> Row(
            Modifier.padding(horizontal = EDGE, vertical = 14.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Sticks(20.dp)
            Text(stringResource(R.string.loading_models), color = kuai.mute, fontSize = 15.sp)
        }
        is Models.Failed -> Column(Modifier.padding(start = 14.dp, end = 14.dp, top = 8.dp, bottom = 4.dp)) {
            // 「重试」自己有 10 的左边距
            Text(stringResource(R.string.models_failed, models.why), color = kuai.bad, fontSize = 13.5.sp, lineHeight = 19.sp, modifier = Modifier.padding(start = 10.dp))
            TextLink(stringResource(R.string.retry), onClick = onReload)
        }
        is Models.Ready, Models.None -> {}
    }
}

/** 思考深度的刻度，左边快、右边深，点一下就换；没有指定的（[at] 是 -1）没有圆点。 */
@Composable
private fun Scale(levels: List<AiLevel>, at: Int, enabled: Boolean, onPick: (String) -> Unit) {
    val p = kuai
    val idle = p.mute.copy(alpha = 0.7f).compositeOver(p.pop)
    Column(Modifier.padding(horizontal = 14.dp)) {
        Row(Modifier.fillMaxWidth().selectableGroup()) {
            levels.forEachIndexed { n, level ->
                Box(
                    Modifier
                        .weight(1f)
                        .height(42.dp)
                        .selectable(n == at, remember { MutableInteractionSource() }, indication = null, enabled = enabled, role = Role.RadioButton) { onPick(level.id) }
                        .semantics { contentDescription = level.name }
                        .drawBehind {
                            val (thick, middle) = 5.dp.toPx() to size.height / 2
                            fun half(right: Boolean, on: Boolean) = drawRect(
                                if (on) p.pri else p.rail,
                                Offset(if (right) size.width / 2 else 0f, middle - thick / 2),
                                Size(size.width / 2, thick),
                            )
                            if (n > 0) half(false, n <= at)
                            if (n < levels.size - 1) half(true, n < at)
                            drawCircle(if (n <= at) p.pri else idle, if (n == at) 10.dp.toPx() else 4.5.dp.toPx())
                        },
                )
            }
        }
        Row(Modifier.fillMaxWidth().padding(horizontal = 10.dp), horizontalArrangement = Arrangement.SpaceBetween) {
            Text(stringResource(R.string.faster), color = p.mute, fontSize = 13.sp)
            Text(stringResource(R.string.smarter), color = p.mute, fontSize = 13.sp)
        }
    }
}

// ---------------- 选项目 ----------------

/** 「不选」那一行的键 */
private const val NONE = "\u0000"

/** 选项目：上面一排工作区，下面一列能搜的项目。[one]：只选一个，点了就算；不是的有「全选」。[none]：还能不选，那一行写什么，后
 * 面一句小字。[group]：打开时照哪一组列。[by]：照什么分的组，不写的是工作区。 */
@Composable
internal fun ItemPick(
    offer: PickOffer,
    chosen: List<String>,
    hint: String,
    one: Boolean = false,
    none: Pair<String, String>? = null,
    group: String = "",
    by: String = "",
    enabled: Boolean = true,
    everywhere: Boolean = false,
    mark: (@Composable (String) -> Unit)? = null,
    onChange: (List<String>) -> Unit,
) {
    val p = kuai
    val items = offer.items
    var query by remember { mutableStateOf("") }
    var picked by remember { mutableStateOf(group) }
    val at = if (offer.tabs.any { it.key == picked }) picked else ""
    val found = remember(items, at, query) { pickShown(items, if (everywhere && query.isNotBlank()) "" else at, query) }
    // 「不选」排在最前面，搜索、看某一组时不列；搜索不分组的照名字列
    val lead = if (one && none != null) 1 else 0
    val all = remember(items, lead) { (if (lead == 1) listOf(NONE) else emptyList()) + items.map { it.id } }
    val blank = if (everywhere) query.isBlank() || none?.first?.contains(query.trim(), ignoreCase = true) == true else at.isEmpty() && query.isBlank()
    val show = remember(found, lead, blank) { (if (lead == 1 && blank) listOf(0) else emptyList()) + found.map { it.toInt() + lead } }
    // 全选时依次打勾：各是第几个
    val late = remember { HashMap<String, Int>() }

    SearchField(query, hint) { query = it }
    if (offer.tabs.isNotEmpty()) {
        SlideStrip(offer.tabs.map { StripItem(it.key, it.name, it.count.toInt()) }, at, by.ifEmpty { stringResource(R.string.workspace) }, Modifier.padding(start = 14.dp, end = 14.dp, bottom = 6.dp)) { picked = it }
    }
    if (!one) {
        val tally = remember(items, found, chosen) { pickTally(items, found, chosen) }
        val (on, total) = tally.on.toInt() to tally.total.toInt()
        val state = if (total > 0 && on == total) ToggleableState.On else if (on > 0) ToggleableState.Indeterminate else ToggleableState.Off
        Row(
            Modifier
                .fillMaxWidth()
                .triStateToggleable(state, remember { MutableInteractionSource() }, indication = null, enabled = enabled && total > 0, role = Role.Checkbox) {
                    late.clear()
                    found.map { items[it.toInt()].id }.filter { (it in chosen) == (state == ToggleableState.On) }.forEachIndexed { n, id -> late[id] = minOf(n, 12) }
                    onChange(pickFlip(items, found, chosen))
                }
                .heightIn(min = 46.dp)
                .padding(horizontal = EDGE),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            Tick(on > 0, part = state == ToggleableState.Indeterminate)
            Text(stringResource(R.string.skill_all), color = p.fg, maxLines = 1, modifier = Modifier.weight(1f))
            if (on > 0) Rolled(stringResource(R.string.pick_some, on, total), on, p.mute) else Rolled(pluralStringResource(R.plurals.pick_projects, total, total), total, p.mute)
        }
        Box(Modifier.fillMaxWidth().padding(horizontal = EDGE).height(1.dp).background(p.line))
    }
    // 高度照全部的估：换工作区、搜索时不跳
    val row = 50.dp * LocalDensity.current.fontScale.coerceIn(1f, 1.6f)
    Box(Modifier.padding(horizontal = 12.dp).height(row * minOf(if (isLandscape()) 3f else 6.4f, all.size.coerceAtLeast(1).toFloat()))) {
        SlideRows(all, show, if (one) chosen.firstOrNull() ?: NONE else null, Modifier.fillMaxSize()) { index ->
            val id = all[index]
            val item = items.getOrNull(index - lead)
            val on = if (id == NONE) chosen.isEmpty() else id in chosen
            val note = if (id == NONE) none?.second.orEmpty() else item?.note.orEmpty()
            Row(
                Modifier
                    .selectable(on, remember { MutableInteractionSource() }, indication = null, enabled = enabled, role = if (one) Role.RadioButton else Role.Checkbox) {
                        late.clear()
                        onChange(if (one) (if (id == NONE) emptyList() else listOf(id)) else if (on) chosen - id else chosen + id)
                    }
                    .padding(horizontal = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(14.dp),
            ) {
                if (!one) Tick(on, late[id] ?: 0)
                mark?.invoke(if (id == NONE) "" else id)
                // 搜索不分组时，不在现在这一组的写出在哪
                val away = item?.takeIf { everywhere && at.isNotEmpty() && query.isNotBlank() && !(if (at == "-") it.groups.isEmpty() else at in it.groups) }
                    ?.let { one -> offer.tabs.firstOrNull { it.key == (one.groups.firstOrNull() ?: "-") }?.name }
                Text(
                    if (id == NONE) none?.first.orEmpty() else item?.name.orEmpty(),
                    color = if (one && on) p.act else p.fg,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f, fill = note.isEmpty() && away == null),
                )
                if (away != null) Text(away, color = p.mute, fontSize = 12.sp, maxLines = 1, modifier = Modifier.background(p.fg.copy(alpha = 0.07f), RoundedCornerShape(6.dp)).padding(horizontal = 7.dp))
                if (note.isNotEmpty()) Text(note, color = p.mute, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.StartEllipsis, modifier = Modifier.weight(1f))
            }
        }
        if (show.isEmpty()) {
            Text(
                if (query.isBlank()) stringResource(R.string.mcp_range_none) else stringResource(R.string.mem_not_found, query.trim()),
                color = p.mute,
                fontSize = 15.sp,
                modifier = Modifier.align(Alignment.Center).padding(horizontal = 16.dp),
            )
        }
    }
}
