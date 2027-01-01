package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.UriHandler
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.PluginLine
import io.github.finmoor.kuai.core.PluginList
import io.github.finmoor.kuai.core.PluginStore
import io.github.finmoor.kuai.core.StoreListener
import io.github.finmoor.kuai.front.IntroRelease
import io.github.finmoor.kuai.front.IntroView
import io.github.finmoor.kuai.front.StoreAct
import io.github.finmoor.kuai.front.StoreAsk
import io.github.finmoor.kuai.front.StoreRow
import io.github.finmoor.kuai.front.StoreTag
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/** 「插件」页的数据变了：照着重新要一遍来画。 */
internal class StoreFeed : StoreListener {
    val turn = MutableStateFlow(0)
    override fun changed() = turn.update { it + 1 }
}

/** 停用、更新前先问的一句，点了「继续」做 [go]。 */
internal class PluginAsking(val ask: StoreAsk, val go: () -> Unit)

/** 要卸载的：会断开、关闭哪些，别的主机跟着卸的那句。 */
internal class PluginRemoving(val line: PluginLine, val closes: String, val also: String)

/** 同步里插件的 key：后面是名字 */
internal const val PLUGIN_KEY = "plg:"

/** 对一个插件做的几样，和先问的几个弹框；「已安装」「插件库」、介绍共用。 */
internal class PluginActs(private val core: Core, private val host: String, val store: PluginStore, private val scope: CoroutineScope) {
    var busy by mutableStateOf(false)
    var error by mutableStateOf<String?>(null)
    var enabling by mutableStateOf<PluginLine?>(null)
    var asking by mutableStateOf<PluginAsking?>(null)

    var removing by mutableStateOf<PluginRemoving?>(null)

    /** 正在选用在哪几台的那个 */
    var hosting by mutableStateOf<String?>(null)
    var setting by mutableStateOf<PluginLine?>(null)
    var adding by mutableStateOf(false)

    /** 批量：装、启用勾着的，到等确认（[PluginStore.batchConfirm]）或做完为止。哪几个没成写在各行和上面一条。 */
    fun batch(block: () -> Unit, done: () -> Unit) {
        if (busy) return
        busy = true
        error = null
        scope.launch {
            call(block).onFailure { error = it.reason() }
            busy = false
            done()
        }
    }

    /** 让主机做一个改动；没成的写原因。 */
    fun run(block: () -> Unit) {
        if (busy) return
        busy = true
        error = null
        scope.launch {
            call(block).onFailure { error = it.reason() }
            busy = false
        }
    }

    /** 点了启用 [line]：先确认；内置的不用。 */
    fun turnOn(line: PluginLine?) {
        val ask = line?.enable ?: return
        if (ask.asks) enabling = line else enable(line.name, ask.digest)
    }

    /** 启用；必填的设置还没填的，接着打开它。 */
    fun enable(name: String, digest: String) = run {
        store.enable(name, digest)
        store.installed()?.plugins?.firstOrNull { it.name == name && it.settings?.lacks == true }?.let { setting = it }
    }

    /** 装、更新的进度和没成的原因写在它那一行，别的照样能点。 */
    fun install(name: String, source: String) {
        scope.launch { call { store.install(name, source) } }
    }

    fun update(name: String) = ask(name, "update") { scope.launch { call { store.update(name) } } }

    /** 有新版的一起更新，一个一个来；要断开连接的合在一起先问一句。 */
    fun updateAll(names: List<String>) {
        val go: () -> Unit = { scope.launch { call { store.updateAll(names) } } }
        scope.launch {
            val ask = call { store.askAll(names) }.getOrNull()
            if (ask == null) go() else asking = PluginAsking(ask, go)
        }
    }

    fun disable(name: String) = ask(name, "disable") { run { store.disable(name) } }

    /** 用在哪几台里点了 [pick]（`all`、`none`、一台的机器标识）。这台不再用的先问。 */
    fun pick(line: PluginLine, pick: String) {
        val span = core.hostPicked(host, line.span, pick)
        val go = { run { store.spread(line.name, span) } }
        if (line.disable && !core.spanHere(host, span)) ask(line.name, "disable", go) else go()
    }

    fun remove(line: PluginLine) {
        scope.launch {
            val closes = call { store.closes(line.name) }.getOrDefault("")
            val also = if (line.alone) "" else call { core.alsoGoneOn(host) }.getOrDefault("")
            removing = PluginRemoving(line, closes, also)
        }
    }

    /** 有正在使用的先问一句，没有的直接做。 */
    private fun ask(name: String, what: String, go: () -> Unit) {
        scope.launch {
            val ask = call { store.ask(name, what) }.getOrNull()
            if (ask == null) go() else asking = PluginAsking(ask, go)
        }
    }
}

@Composable
internal fun toneColor(tone: String): Color {
    val p = kuai
    return when (tone) {
        "warn" -> p.wait
        "bad" -> p.bad
        else -> p.mute
    }
}

/** 「插件库」：按用途筛选，一行一个或一张张卡片（`cards`），点开看介绍；搜索在底部。`choosing`：正在勾选。`turn` 变了重新画。 */
@Composable
internal fun StoreList(
    store: PluginStore,
    turn: Int,
    list: PluginList?,
    live: Boolean,
    scroll: LazyListState,
    pad: PaddingValues,
    query: String,
    tag: String,
    source: String,
    shots: PluginShots,
    cards: Boolean,
    choosing: Boolean,
    onTag: (String) -> Unit,
    onSource: (String) -> Unit,
    onRead: () -> Unit,
    onSources: () -> Unit,
    onInstall: () -> Unit,
    onSettings: (String) -> Unit,
    // 按住一个开始勾选
    onChoose: (StoreRow) -> Unit,
    onOpen: (StoreRow) -> Unit,
) {
    val view = remember(turn, query, tag, source) { store.view(query, tag, source, zoneMinutes()) }
    val reading = remember(turn) { store.reading() }
    if (view == null || view.waiting) return Below(pad) { Waiting(stringResource(if (live) R.string.reading else R.string.host_not_connected)) }
    if (view.failed.isNotEmpty()) {
        return Rolling(pad) {
            ViewNotes(
                R.drawable.ic_cloud_off,
                stringResource(R.string.store_failed),
                view.failed,
                listOf(
                    stringResource(if (reading) R.string.reading else R.string.retry) to onRead,
                    stringResource(R.string.plugin_install_source) to onInstall,
                ),
            )
        }
    }
    BoxWithConstraints(Modifier.fillMaxSize()) {
        // 横屏、平板上一排几张
        val columns = ((minOf(maxWidth, CONTENT_MAX) - EDGE * 2 + 14.dp) / 290.dp).toInt().coerceAtLeast(1)
        LazyColumn(Modifier.fillMaxSize(), scroll, pad.wideIn(maxWidth)) {
            item(key = "find") {
                Column {
                    view.note?.let { BatchNotice(it, onSettings) { store.batchShut() } }
                    if (view.stale.isNotEmpty()) {
                        val look = view.staleAct.act == "sources"
                        Notice(R.drawable.ic_triangle_alert, view.stale) {
                            if (reading && !look) Sticks(20.dp) else TextLink(view.staleAct.label, onClick = if (look) onSources else onRead)
                        }
                    }
                    StoreTags(view.tags, view.sources, tag, view.source, onTag, onSource)
                }
            }
            if (view.empty.isNotEmpty()) item(key = "empty") { Blank(R.drawable.ic_search, view.empty) }
            val tap = { row: StoreRow ->
                when {
                    !choosing -> onOpen(row)
                    row.pick.act.isNotEmpty() -> store.toggle(row.name, row.source)
                }
            }
            val hold = { row: StoreRow -> if (!choosing && row.pick.act.isNotEmpty()) onChoose(row) }
            // 几个插件源里可能有同名的
            if (cards) {
                items(view.rows.chunked(columns), key = { some -> "cards ${some[0].source} ${some[0].name}" }) { some ->
                    Row(Modifier.padding(start = EDGE, end = EDGE, bottom = 14.dp), horizontalArrangement = Arrangement.spacedBy(14.dp)) {
                        some.forEach { row -> StoreCard(shots, row, list?.plugins?.firstOrNull { it.name == row.name }, choosing, Modifier.weight(1f), { hold(row) }) { tap(row) } }
                        repeat(columns - some.size) { Spacer(Modifier.weight(1f)) }
                    }
                }
            } else {
                items(view.rows, key = { row -> "row ${row.source} ${row.name}" }) { row ->
                    StoreLine(shots, row, list?.plugins?.firstOrNull { it.name == row.name }, choosing, { hold(row) }) { tap(row) }
                }
            }
            item(key = "end") { Lead(view.fetched, Modifier.padding(top = 12.dp)) }
        }
    }
}

/** 几个来源时上面一排是来源；下面一排小牌是各个用途，各带几个。 */
@Composable
internal fun StoreTags(tags: List<StoreTag>, sources: List<StoreTag>, now: String, source: String, onTag: (String) -> Unit, onSource: (String) -> Unit = {}) {
    val p = kuai
    if (sources.isNotEmpty()) {
        SlideStrip(sources.map { StripItem(it.id, it.label, it.count.toInt()) }, source, stringResource(R.string.source), Modifier.padding(start = 18.dp, top = 8.dp, end = 18.dp), onSource)
    }
    Row(
        Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(start = 18.dp, top = 10.dp, end = 18.dp, bottom = 8.dp),
        horizontalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        tags.forEach { tag ->
            val on = tag.id == now
            Tag(tag.label, on, trail = { Text(tag.count.toString(), color = if (on) p.mute else p.dim, fontSize = 13.sp, maxLines = 1) }) { onTag(tag.id) }
        }
    }
}

/** 插件源的名字太长的只留两头：介绍还看得到；全的在介绍页。 */
private fun shortSource(name: String): String = if (name.length <= 32) name else "${name.take(18)}…${name.takeLast(13)}"

/** 插件库里一个的状态：没装的不写。`line`：装着的。 */
@Composable
private fun StoreState(row: StoreRow, line: PluginLine?) {
    val p = kuai
    val act = row.act
    val (text, color) = when (act.act) {
        "install" -> "" to p.mute
        "update" -> line?.newer.orEmpty() to p.fg
        "enable" -> line?.state.orEmpty() to toneColor(line?.tone.orEmpty())
        else -> act.label to if (act.tone == "bad") p.bad else p.mute
    }
    Tail(text, if (row.failed) p.bad else color)
    if (act.tone == "busy") Sticks(20.dp)
}

/** 名字下面：第三方插件源的前面写来源；勾选时不能勾的写原因。 */
private fun StoreRow.said(choosing: Boolean): String =
    if (choosing && pick.act.isEmpty() && pick.tip.isNotEmpty()) pick.tip else listOf(shortSource(from), about).filter { it.isNotEmpty() }.joinToString(" · ")

/** 一行：封面、名称、介绍，右边是状态。装、启用、更新都在介绍里。 */
@Composable
private fun StoreLine(shots: PluginShots, row: StoreRow, line: PluginLine?, choosing: Boolean, onLong: () -> Unit, onClick: () -> Unit) {
    val off = choosing && row.pick.act.isEmpty()
    RowItem(
        row.name,
        sub = row.said(choosing),
        subLines = if (row.failed) 3 else 2,
        subColor = if (row.failed) kuai.bad else null,
        lead = {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                if (choosing) PickMark(row.pick)
                PluginCover(shots, row.shot, PLUGIN_ICONS[row.icon] ?: R.drawable.ic_package, Modifier.size(72.dp, 45.dp), corner = 9.dp, mark = 20.dp)
            }
        },
        off = off,
        on = choosing && row.pick.on,
        onLong = onLong,
        onClick = onClick,
    ) { StoreState(row, line) }
}

/** 一张卡片：封面，名称和状态，介绍。 */
@Composable
private fun StoreCard(shots: PluginShots, row: StoreRow, line: PluginLine?, choosing: Boolean, modifier: Modifier, onLong: () -> Unit, onClick: () -> Unit) {
    val p = kuai
    val shape = RoundedCornerShape(18.dp)
    val on = choosing && row.pick.on
    Column(
        modifier
            .clip(shape)
            .background(p.hov)
            .then(if (on) Modifier.border(1.5.dp, p.pri, shape) else Modifier)
            .tap(shape = shape, onLong = onLong, onClick = onClick)
            .padding(10.dp),
    ) {
        Box {
            PluginCover(shots, row.shot, PLUGIN_ICONS[row.icon] ?: R.drawable.ic_package, Modifier.fillMaxWidth().aspectRatio(1.6f), corner = 11.dp)
            if (choosing) PickMark(row.pick, Modifier.padding(10.dp).background(p.bg, RoundedCornerShape(7.dp)))
        }
        Row(
            Modifier.padding(start = 6.dp, end = 6.dp, top = 11.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(row.name, color = p.fg, fontSize = 16.sp, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
            StoreState(row, line)
        }
        Text(
            row.said(choosing),
            color = if (row.failed) p.bad else p.mute,
            fontSize = 13.5.sp,
            lineHeight = 19.sp,
            maxLines = 3,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.padding(start = 6.dp, end = 6.dp, top = 3.dp, bottom = 4.dp),
        )
    }
}

/** 一个插件的介绍：说明、更新记录、提供、启用后能做什么、信息；主按钮固定在底部。`source`：哪个插件源里的，空的先看装着的。 */
@Composable
internal fun IntroScreen(
    store: PluginStore,
    turn: Int,
    name: String,
    source: String,
    live: Boolean,
    acts: PluginActs,
    shots: PluginShots,
    onMore: (PluginLine) -> Unit,
    onStop: (PluginLine) -> Unit,
    onBack: () -> Unit,
) {
    BackHandler(onBack = onBack)
    var big by remember(name, source) { mutableStateOf<FilePage.Shot?>(null) }
    val p = kuai
    val context = LocalContext.current
    val intro = remember(turn, name, source) { store.intro(name, source, zoneMinutes()) }
    // 更新以后换成新一版的说明
    LaunchedEffect(name, source, live, intro?.line?.version) { if (live) call { store.readIntro(name, source) } }
    val links = remember(context) {
        object : UriHandler {
            // 说明里的相对地址是它仓库里的文件，这里打不开
            override fun openUri(uri: String) {
                if (uri.contains("://")) openUrl(context, uri)
            }
        }
    }
    val view = intro?.view
    val line = intro?.line
    val foot = view != null && (view.act.label.isNotEmpty() || line?.disable == true || line?.settings != null)
    Page(
        head = {
            // 第三方插件源的名字可能很长，放最后：先截它
            val sub = view?.let { listOf(it.version, it.resident, it.state, it.from).filter { one -> one.isNotEmpty() }.joinToString(" · ") }
            TopBar(name, onBack, sub = sub) {
                if (line != null) BarButton(R.drawable.ic_ellipsis, stringResource(R.string.more)) { onMore(line) }
            }
        },
        foot = if (view != null && foot) ({ IntroFoot(view, line, live, acts, onStop) }) else null,
    ) { pad ->
        if (view == null) {
            val waits = remember(turn) { store.reading() || store.installed() == null }
            return@Page Below(pad) {
                when {
                    !live -> Waiting(stringResource(R.string.host_not_connected))
                    waits -> Waiting(stringResource(R.string.reading))
                    else -> Blank(R.drawable.ic_package, stringResource(R.string.store_none, name))
                }
            }
        }
        Rolling(pad) {
            if (!foot) ErrorLine(acts.error)
            SelectionContainer {
                Column {
                    if (view.trouble.isNotEmpty()) Notice(R.drawable.ic_triangle_alert, view.trouble, p.bad, lines = 12)
                    if (view.wrong.isNotEmpty()) Notice(R.drawable.ic_triangle_alert, view.wrong.joinToString("\n"), lines = 12)
                }
            }
            IntroShots(shots, view.shots, PLUGIN_ICONS[view.icon] ?: R.drawable.ic_package) { big = it }
            CompositionLocalProvider(LocalUriHandler provides links) {
                if (intro.waiting) {
                    Waiting(stringResource(R.string.reading))
                } else {
                    Markdown(view.readme, modifier = Modifier.padding(horizontal = EDGE, vertical = 8.dp))
                }
            }
            if (intro.error.isNotEmpty()) Lead(stringResource(R.string.intro_failed, intro.error), Modifier.padding(top = 4.dp))
            IntroMore(view)
        }
    }
    big?.let { ShotScreen(it, name) { big = null } }
}

/** 说明下面的几段。 */
@Composable
private fun IntroMore(view: IntroView) {
    val context = LocalContext.current
    if (view.changes.isNotEmpty()) {
        SectionLabel(stringResource(R.string.release_notes))
        view.changes.forEach { Release(it) }
    }
    if (view.gives.isNotEmpty()) {
        SectionLabel(stringResource(R.string.store_gives))
        view.gives.forEach { one ->
            IntroPair(one.kind, one.name, PLUGIN_ICONS[one.icon] ?: R.drawable.ic_package, dim = !one.known)
        }
    }
    if (view.points.isNotEmpty()) {
        SectionLabel(stringResource(R.string.store_points))
        Bullets(view.points)
    }
    if (view.facts.isNotEmpty()) {
        SectionLabel(stringResource(R.string.store_facts))
        view.facts.forEach { fact ->
            IntroPair(fact.name, fact.value, mono = fact.mono, onClick = fact.url.takeIf { it.isNotEmpty() }?.let { { openUrl(context, it) } })
        }
    }
}

@Composable
private fun Release(one: IntroRelease) {
    val p = kuai
    Row(Modifier.padding(start = EDGE, end = EDGE, bottom = 4.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        Text(one.version, color = p.fg, fontSize = 14.sp, fontFamily = FontFamily.Monospace, modifier = Modifier.alignByBaseline())
        Text(one.date, color = p.dim, fontSize = 13.sp, modifier = Modifier.alignByBaseline())
    }
    Bullets(one.items)
}

@Composable
private fun Bullets(items: List<String>) {
    val p = kuai
    Column(Modifier.padding(start = EDGE, end = EDGE, bottom = 10.dp), verticalArrangement = Arrangement.spacedBy(3.dp)) {
        items.forEach { item ->
            Row(horizontalArrangement = Arrangement.spacedBy(9.dp)) {
                Text("•", color = p.dim, fontSize = 14.5.sp, lineHeight = 21.sp)
                Text(item, color = p.fg, fontSize = 14.5.sp, lineHeight = 21.sp, modifier = Modifier.weight(1f))
            }
        }
    }
}

/** 名称和值；`onClick`：能点开的。 */
@Composable
private fun IntroPair(name: String, value: String, icon: Int? = null, dim: Boolean = false, mono: Boolean = false, onClick: (() -> Unit)? = null) {
    val p = kuai
    Row(
        Modifier
            .fillMaxWidth()
            .then(if (onClick != null) Modifier.rowTap(onClick = onClick) else Modifier)
            .heightIn(min = 44.dp)
            .padding(horizontal = EDGE, vertical = 9.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        if (icon != null) Ico(icon, p.mute, size = 18.dp)
        Text(name, color = p.mute, fontSize = 14.5.sp, modifier = Modifier.widthIn(max = 150.dp))
        Text(
            value,
            color = if (dim) p.dim else p.fg,
            textDecoration = if (onClick != null) TextDecoration.Underline else null,
            fontSize = if (mono) 13.sp else 14.5.sp,
            lineHeight = 20.sp,
            fontFamily = if (mono) FontFamily.Monospace else null,
            textAlign = TextAlign.End,
            modifier = Modifier.weight(1f),
        )
    }
}

/** 底部：装、启用、更新是主按钮；没什么要做的是「停用」，有设置的在左边另有「设置」。 */
@Composable
private fun IntroFoot(view: IntroView, line: PluginLine?, live: Boolean, acts: PluginActs, onStop: (PluginLine) -> Unit) {
    val act = view.act
    val stops = act.label.isEmpty() && line?.disable == true
    val on = live && !acts.busy
    // 做不了的说明原因
    FootColumn(if (act.act.isEmpty() && act.tip != act.label) act.tip else "", acts.error) {
        Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            if (line?.settings != null) Btn(stringResource(R.string.settings), Modifier.weight(1f), Kind.SOFT, wide = true, enabled = on) { acts.setting = line }
            if (act.label.isNotEmpty()) ActButton(act, on, Modifier.weight(1f)) { acts.act(view, line) }
            if (stops) Btn(stringResource(R.string.disable), Modifier.weight(1f), Kind.SOFT, wide = true, enabled = on, busy = acts.busy) { line?.let(onStop) }
        }
    }
}

private fun PluginActs.act(view: IntroView, line: PluginLine?) = when (view.act.act) {
    "install" -> install(view.name, view.source)
    "update" -> update(view.name)
    "enable" -> turnOn(line)
    else -> {}
}

@Composable
private fun ActButton(act: StoreAct, on: Boolean, modifier: Modifier, onClick: () -> Unit) {
    if (act.primary && act.act.isNotEmpty()) {
        Btn(act.label, modifier, Kind.MAIN, wide = true, enabled = on, onClick = onClick)
    } else {
        Btn(act.label, modifier, Kind.SOFT, wide = true, enabled = on && act.act.isNotEmpty(), busy = act.tone == "busy", onClick = onClick)
    }
}
