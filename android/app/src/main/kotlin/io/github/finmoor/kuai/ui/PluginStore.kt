package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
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
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.PluginLine
import io.github.finmoor.kuai.core.PluginList
import io.github.finmoor.kuai.core.PluginStore
import io.github.finmoor.kuai.core.StoreListener
import io.github.finmoor.kuai.front.IntroRelease
import io.github.finmoor.kuai.front.IntroView
import io.github.finmoor.kuai.front.StoreAct
import io.github.finmoor.kuai.front.StoreAsk
import io.github.finmoor.kuai.front.StoreRow
import io.github.finmoor.kuai.front.StoreView
import java.util.TimeZone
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

/** 对一个插件做的几样，和先问的几个弹框；「已安装」「插件库」、介绍共用。 */
internal class PluginActs(val store: PluginStore, private val scope: CoroutineScope) {
    var busy by mutableStateOf(false)
    var error by mutableStateOf<String?>(null)
    var enabling by mutableStateOf<PluginLine?>(null)
    var asking by mutableStateOf<PluginAsking?>(null)

    /** 要卸载的，和会断开、关闭哪些 */
    var removing by mutableStateOf<Pair<PluginLine, String>?>(null)
    var copying by mutableStateOf<PluginLine?>(null)
    var setting by mutableStateOf<PluginLine?>(null)
    var adding by mutableStateOf(false)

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

    fun disable(name: String) = ask(name, "disable") { run { store.disable(name) } }

    fun remove(line: PluginLine) {
        scope.launch { removing = line to call { store.closes(line.name) }.getOrDefault("") }
    }

    /** 有正在使用的先问一句，没有的直接做。 */
    private fun ask(name: String, what: String, go: () -> Unit) {
        scope.launch {
            val ask = call { store.ask(name, what) }.getOrNull()
            if (ask == null) go() else asking = PluginAsking(ask, go)
        }
    }
}

/** 比世界时早几分钟。 */
internal fun zoneMinutes(): Int = TimeZone.getDefault().getOffset(System.currentTimeMillis()) / 60_000

@Composable
internal fun toneColor(tone: String): Color {
    val p = kuai
    return when (tone) {
        "ok" -> p.green
        "warn" -> p.waitText
        "bad" -> p.red
        else -> p.mute
    }
}

/** 「插件库」：搜索、按用途筛选，一行一个，点开看介绍。`turn` 变了重新画。 */
@Composable
internal fun StoreList(
    store: PluginStore,
    turn: Int,
    list: PluginList?,
    live: Boolean,
    scroll: LazyListState,
    query: String,
    tag: String,
    source: String,
    onQuery: (String) -> Unit,
    onTag: (String) -> Unit,
    onSource: (String) -> Unit,
    onRead: () -> Unit,
    onSources: () -> Unit,
    onInstall: () -> Unit,
    onOpen: (StoreRow) -> Unit,
) {
    val p = kuai
    val view = remember(turn, query, tag, source) { store.view(query, tag, source, zoneMinutes()) }
    val reading = remember(turn) { store.reading() }
    if (view == null || view.waiting) {
        Waiting(stringResource(if (live) R.string.reading else R.string.host_not_connected))
        return
    }
    if (view.failed.isNotEmpty()) {
        Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState())) {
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
        return
    }
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val side = sideOf(maxWidth)
        LazyColumn(Modifier.fillMaxSize(), scroll, contentPadding = PaddingValues(start = side, end = side)) {
            item(key = "find") {
                Column {
                    if (view.stale.isNotEmpty()) {
                        val look = view.staleAct.act == "sources"
                        Strip(
                            R.drawable.ic_triangle_alert,
                            view.stale,
                            spin = reading && !look,
                            action = view.staleAct.label,
                            lines = 4,
                            onAction = if (look) onSources else onRead,
                        )
                    }
                    SearchField(query, stringResource(R.string.search_plugins), onChange = onQuery)
                    StoreTags(view, tag, onTag, onSource)
                }
            }
            if (view.empty.isNotEmpty()) {
                item(key = "empty") {
                    Text(
                        view.empty,
                        color = p.mute,
                        fontSize = 14.5.sp,
                        textAlign = TextAlign.Center,
                        modifier = Modifier.fillMaxWidth().padding(horizontal = 24.dp, vertical = 40.dp),
                    )
                }
            }
            // 几个插件源里可能有同名的
            itemsIndexed(view.rows, key = { _, row -> "row ${row.source} ${row.name}" }) { index, row ->
                Box(Modifier.padding(horizontal = 16.dp)) {
                    CardPart(index == 0, index == view.rows.lastIndex, inset = 68.dp) {
                        StoreLine(row, list?.plugins?.firstOrNull { it.name == row.name }) { onOpen(row) }
                    }
                }
            }
            item(key = "end") {
                Text(
                    view.fetched,
                    color = p.dim,
                    fontSize = 12.5.sp,
                    textAlign = TextAlign.Center,
                    modifier = Modifier.fillMaxWidth().padding(16.dp).navigationBarsPadding(),
                )
            }
        }
    }
}

/** 一排小牌：来源（几个插件源时才有，点了选）在前，后面是各个用途，各带几个。 */
@Composable
private fun StoreTags(view: StoreView, now: String, onTag: (String) -> Unit, onSource: (String) -> Unit) {
    val p = kuai
    var picking by remember { mutableStateOf(false) }
    Row(
        Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(start = 16.dp, end = 16.dp, bottom = 12.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        view.sources.firstOrNull { it.id == view.source }?.let { from ->
            val on = from.id.isNotEmpty()
            StoreChip(on, Modifier.clickable(role = Role.DropdownList) { picking = true }) {
                Text(
                    from.label,
                    color = if (on) p.fg else p.mute,
                    fontSize = 14.sp,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.widthIn(max = 200.dp),
                )
                Ico(R.drawable.ic_chevron_down, p.dim, size = 15.dp)
            }
        }
        view.tags.forEach { tag ->
            val on = tag.id == now
            StoreChip(on, Modifier.selectable(selected = on, role = Role.Tab) { onTag(tag.id) }) {
                Text(tag.label, color = if (on) p.fg else p.mute, fontSize = 14.sp, maxLines = 1)
                Text(tag.count.toString(), color = p.dim, fontSize = 12.5.sp, maxLines = 1)
            }
        }
    }
    if (picking) {
        PickSheet(stringResource(R.string.plugin_sources), onDismiss = { picking = false }) {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                view.sources.forEach { one ->
                    PickLine(
                        one.label,
                        on = one.id == view.source,
                        lines = 3,
                        trail = { if (one.id.isNotEmpty()) Text(one.count.toString(), color = p.mute, fontSize = 13.sp) },
                    ) {
                        picking = false
                        onSource(one.id)
                    }
                }
            }
        }
    }
}

@Composable
private fun StoreChip(on: Boolean, click: Modifier, content: @Composable RowScope.() -> Unit) {
    val p = kuai
    val shape = RoundedCornerShape(12.dp)
    Row(
        Modifier
            .heightIn(min = 36.dp)
            .clip(shape)
            .background(if (on) p.sel else p.surf)
            .border(1.5.dp, if (on) p.acc else Color.Transparent, shape)
            .then(click)
            .padding(horizontal = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        content = content,
    )
}

/** 插件源的名字太长的只留两头：介绍还看得到；全的在介绍页。 */
private fun shortSource(name: String): String = if (name.length <= 32) name else "${name.take(18)}…${name.takeLast(13)}"

/** 一行：图标牌、名字、介绍（第三方插件源的前面写来源），右边是状态。装、启用、更新都在介绍里。`line`：装着的。 */
@Composable
private fun StoreLine(row: StoreRow, line: PluginLine?, onClick: () -> Unit) {
    val p = kuai
    Row(
        Modifier.fillMaxWidth().clickable(onClick = onClick).heightIn(min = 64.dp).padding(start = 14.dp, end = 10.dp, top = 8.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        IconTile { Ico(PLUGIN_ICONS[row.icon] ?: R.drawable.ic_package, it, size = 20.dp) }
        Column(Modifier.weight(1f)) {
            Text(row.name, color = p.fg, fontSize = 15.5.sp, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(
                buildAnnotatedString {
                    if (row.from.isNotEmpty()) withStyle(SpanStyle(color = p.mute)) { append("${shortSource(row.from)} · ") }
                    append(row.about)
                },
                color = if (row.failed) p.red else p.mute,
                fontSize = 13.sp,
                lineHeight = 18.sp,
                maxLines = if (row.failed) 3 else 2,
                overflow = TextOverflow.Ellipsis,
            )
        }
        val act = row.act
        if (act.tone == "busy") Spinner(14.dp)
        val (text, color) = when (act.act) {
            "install" -> "" to p.dim
            "update" -> line?.newer.orEmpty() to p.accText
            "enable" -> line?.state.orEmpty() to toneColor(line?.tone.orEmpty())
            else -> act.label to if (act.tone == "bad") p.red else p.dim
        }
        if (text.isNotEmpty()) {
            Text(text, color = color, fontSize = 12.5.sp, textAlign = TextAlign.End, maxLines = 2, modifier = Modifier.widthIn(max = 110.dp))
        }
        Ico(R.drawable.ic_chevron_right, p.dim, size = 18.dp)
    }
}

/** 一个插件的介绍：说明、更新记录、提供、启用后能做什么、信息；主按钮固定在底部。`source`：哪个插件源里的，空的先看装着的。 */
@Composable
internal fun IntroScreen(store: PluginStore, turn: Int, name: String, source: String, live: Boolean, acts: PluginActs, onMore: (PluginLine) -> Unit, onBack: () -> Unit) {
    BackHandler(onBack = onBack)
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
    Column(Modifier.fillMaxSize().background(p.bg).statusBarsPadding().navigationBarsPadding()) {
        val view = intro?.view
        val line = intro?.line
        // 第三方插件源的名字可能很长，放最后：先截它
        val sub = view?.let { listOf(it.version, it.resident, it.state, it.from).filter { one -> one.isNotEmpty() }.joinToString(" · ") }
        TitleBar(name, sub, onBack) {
            if (line != null) BarButton(R.drawable.ic_ellipsis_vertical, stringResource(R.string.more)) { onMore(line) }
        }
        if (view == null) {
            val waits = remember(turn) { store.reading() || store.installed() == null }
            Waiting(
                when {
                    !live -> stringResource(R.string.host_not_connected)
                    waits -> stringResource(R.string.reading)
                    else -> stringResource(R.string.store_none, name)
                },
            )
            return@Column
        }
        Column(Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState())) {
            Column(Modifier.wide()) {
                ErrorLine(acts.error)
                if (view.trouble.isNotEmpty()) TroubleBox(listOf(view.trouble), bad = true)
                if (view.wrong.isNotEmpty()) TroubleBox(view.wrong, bad = false)
                CompositionLocalProvider(LocalUriHandler provides links) {
                    if (intro.waiting) {
                        Row(Modifier.padding(20.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                            Spinner(16.dp)
                            Text(stringResource(R.string.reading), color = p.mute, fontSize = 14.sp)
                        }
                    } else {
                        Markdown(view.readme, modifier = Modifier.padding(horizontal = 20.dp, vertical = 8.dp))
                    }
                }
                if (intro.error.isNotEmpty()) {
                    Text(
                        stringResource(R.string.intro_failed, intro.error),
                        color = p.mute,
                        fontSize = 13.sp,
                        lineHeight = 19.sp,
                        modifier = Modifier.padding(horizontal = 20.dp, vertical = 4.dp),
                    )
                }
                IntroMore(view)
            }
        }
        IntroFoot(view, line, live, acts)
    }
}

@Composable
private fun TroubleBox(lines: List<String>, bad: Boolean) {
    val p = kuai
    val color = if (bad) p.red else p.waitText
    Row(
        Modifier
            .padding(horizontal = 16.dp, vertical = 6.dp)
            .fillMaxWidth()
            .clip(RoundedCornerShape(14.dp))
            .background(if (bad) p.red.copy(alpha = 0.12f) else p.waitBg)
            .padding(horizontal = 14.dp, vertical = 11.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Ico(R.drawable.ic_triangle_alert, color, size = 17.dp)
        SelectionContainer(Modifier.weight(1f)) {
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                lines.forEach { Text(it, color = color, fontSize = 13.5.sp, lineHeight = 20.sp) }
            }
        }
    }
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
        Group {
            view.gives.forEachIndexed { index, one ->
                if (index > 0) RowLine()
                IntroPair(one.kind, one.name, PLUGIN_ICONS[one.icon] ?: R.drawable.ic_package, dim = !one.known)
            }
        }
    }
    if (view.points.isNotEmpty()) {
        SectionLabel(stringResource(R.string.store_points))
        Bullets(view.points)
    }
    if (view.facts.isNotEmpty()) {
        SectionLabel(stringResource(R.string.store_facts))
        Group {
            view.facts.forEachIndexed { index, fact ->
                if (index > 0) RowLine()
                IntroPair(fact.name, fact.value, mono = fact.mono, onClick = fact.url.takeIf { it.isNotEmpty() }?.let { { openUrl(context, it) } })
            }
        }
    }
    Spacer(Modifier.height(20.dp))
}

@Composable
private fun Release(one: IntroRelease) {
    val p = kuai
    Row(Modifier.padding(start = 20.dp, end = 20.dp, bottom = 4.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        Text(one.version, color = p.fg, fontSize = 14.sp, fontFamily = FontFamily.Monospace, modifier = Modifier.alignByBaseline())
        Text(one.date, color = p.dim, fontSize = 13.sp, modifier = Modifier.alignByBaseline())
    }
    Bullets(one.items)
}

@Composable
private fun Bullets(items: List<String>) {
    val p = kuai
    Column(Modifier.padding(start = 20.dp, end = 20.dp, bottom = 10.dp), verticalArrangement = Arrangement.spacedBy(3.dp)) {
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
            .then(if (onClick != null) Modifier.clickable(onClick = onClick) else Modifier)
            .heightIn(min = 48.dp)
            .padding(horizontal = 16.dp, vertical = 11.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        if (icon != null) Ico(icon, p.mute, size = 18.dp)
        Text(name, color = p.mute, fontSize = 14.5.sp, modifier = Modifier.widthIn(max = 150.dp))
        Text(
            value,
            color = if (onClick != null) p.accText else if (dim) p.dim else p.fg,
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
private fun IntroFoot(view: IntroView, line: PluginLine?, live: Boolean, acts: PluginActs) {
    val act = view.act
    val stops = act.label.isEmpty() && line?.disable == true
    val settings = line?.settings != null
    if (act.label.isEmpty() && !stops && !settings) return
    val on = live && !acts.busy
    // 做不了的说明原因
    if (act.act.isEmpty() && act.tip.isNotEmpty() && act.tip != act.label) {
        Text(
            act.tip,
            color = kuai.mute,
            fontSize = 13.sp,
            lineHeight = 19.sp,
            textAlign = TextAlign.Center,
            modifier = Modifier.wide().fillMaxWidth().padding(start = 20.dp, end = 20.dp, top = 8.dp),
        )
    }
    Row(
        Modifier.wide().padding(start = 16.dp, end = 16.dp, top = 10.dp, bottom = 12.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        if (settings) Box(Modifier.weight(1f)) { PlainButton(stringResource(R.string.settings), on) { acts.setting = line } }
        if (act.label.isNotEmpty()) Box(Modifier.weight(1f)) { ActButton(act, on) { acts.act(view, line) } }
        if (stops) Box(Modifier.weight(1f)) { PlainButton(stringResource(R.string.disable), on, busy = acts.busy) { acts.disable(view.name) } }
    }
}

private fun PluginActs.act(view: IntroView, line: PluginLine?) = when (view.act.act) {
    "install" -> install(view.name, view.source)
    "update" -> update(view.name)
    "enable" -> turnOn(line)
    else -> {}
}

@Composable
private fun ActButton(act: StoreAct, on: Boolean, onClick: () -> Unit) {
    if (act.primary && act.act.isNotEmpty()) {
        WideButton(act.label, enabled = on, busy = false, onClick = onClick)
    } else {
        PlainButton(act.label, on && act.act.isNotEmpty(), busy = act.tone == "busy", onClick = onClick)
    }
}

/** 浅底的底部按钮；`busy` 时字前面转圈。 */
@Composable
internal fun PlainButton(text: String, on: Boolean, busy: Boolean = false, onClick: () -> Unit) {
    val p = kuai
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 52.dp)
            .clip(RoundedCornerShape(16.dp))
            .background(p.surf)
            .clickable(enabled = on, onClick = onClick)
            .padding(horizontal = 12.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally),
    ) {
        if (busy) Spinner(16.dp)
        Text(text, color = if (on) p.fg else p.dim, fontSize = 16.sp, fontWeight = FontWeight.SemiBold, textAlign = TextAlign.Center)
    }
}
