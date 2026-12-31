package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.sourceAsks
import io.github.finmoor.kuai.core.sourceHome
import io.github.finmoor.kuai.core.sourceMore
import io.github.finmoor.kuai.core.sourcePage
import io.github.finmoor.kuai.core.sourceRemoval
import io.github.finmoor.kuai.front.SrcItem
import io.github.finmoor.kuai.front.SrcRemoval
import io.github.finmoor.kuai.front.SrcRow
import io.github.finmoor.kuai.front.SrcSection
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import org.json.JSONObject

// 主机页 →「来源」（同网页「管理此主机」的那一页）：插件、技能、MCP 服务共用的一份名单；添加技能、添加 MCP 两页里按来源分的几段。
// 写什么字、怎么分段都由核心定（fr_front::sources），这里只画、只调接口。

// ---------------- 名单 ----------------

/** 主机上的名单；改完再读一遍。 */
@Stable
private class SourceDesk(val core: Core, val host: String, private val scope: CoroutineScope) {
    /** 主机回的那一份（核心认的 JSON）；没读到过是空的 */
    var list by mutableStateOf<String?>(null)
        private set
    var error by mutableStateOf<String?>(null)
    var reading by mutableStateOf(false)
        private set
    /** 移除时要看装着哪些技能；读不到的当没有 */
    var shelf = ""
        private set

    /** [refresh]：各个来源都重新取一遍。 */
    suspend fun load(refresh: Boolean = false) {
        reading = true
        call { core.sourceList(host, refresh) }.fold({
            list = it
            error = null
        }, { error = it.reason() })
        reading = false
        shelf = call { core.skillsList(host) }.getOrDefault("")
    }

    fun refresh() {
        scope.launch { load(refresh = true) }
    }

    /** 没成的原因；成了是空的，名单也读过了。 */
    suspend fun tried(block: () -> Unit): String? = call(block).fold({
        load()
        null
    }, { it.reason() })

    /** 改一项设置，没成的写在页上。 */
    fun set(block: () -> Unit) {
        scope.launch { tried(block)?.let { error = it } }
    }
}

/** `live`：连着。 */
@Composable
internal fun SourcesScreen(core: Core, host: String, live: Boolean, onBack: () -> Unit) {
    BackHandler(onBack = onBack)
    val scope = rememberCoroutineScope()
    val desk = remember(core, host) { SourceDesk(core, host, scope) }
    // 别的主机上改的同步过来：重读
    val turn = syncTurn(host)
    LaunchedEffect(desk, live, turn) { if (live) desk.load() }
    val rows = remember(desk.list) { desk.list?.let { sourceHome(it, zoneMinutes()) } }
    var open by remember { mutableStateOf<String?>(null) }
    var adding by remember { mutableStateOf(false) }
    var removing by remember { mutableStateOf<Pair<String, SrcRemoval>?>(null) }
    Page(head = {
        TopBar(stringResource(R.string.sources), onBack, trail = if (rows == null || !live) null else ({
            BarButton(R.drawable.ic_refresh_cw, stringResource(R.string.refresh), busy = desk.reading) { desk.refresh() }
            BarButton(R.drawable.ic_plus, stringResource(R.string.source_add)) { adding = true }
        }))
    }) { pad ->
        Rolling(pad) {
            Lead(stringResource(R.string.sources_sub))
            ErrorLine(desk.error)
            if (rows == null && desk.error == null) Waiting(stringResource(if (live) R.string.reading else R.string.host_not_connected))
            rows.orEmpty().forEach { one ->
                if (one.switch) {
                    SwitchRow(one.name, one.on, sub = listOf(one.line, one.note).filled(), icon = sourceIcon(one), enabled = live) { on -> desk.set { core.sourceSwitch(host, one.url, on) } }
                } else {
                    SourceLine(one) { open = one.url }
                }
            }
            Spacer(Modifier.height(18.dp))
        }
    }
    rows?.firstOrNull { it.url == open }?.let { one ->
        Sheet({ open = null }, one.name, scroll = true) {
            Mono(one.url)
            SheetText(listOf(one.line, one.note).filled())
            ErrorLine(one.error)
            if (one.joins) SwitchRow(stringResource(R.string.source_auto), one.auto, enabled = live) { on -> desk.set { core.sourceJoin(host, one.url, on) } }
            if (one.remove && live) {
                MenuSep()
                MenuRow(R.drawable.ic_trash, stringResource(R.string.remove_ellipsis), danger = true) {
                    open = null
                    removing = sourceRemoval(desk.list.orEmpty(), one.url, desk.shelf)?.let { one.url to it }
                }
            }
        }
    }
    if (adding) AddSheet(desk, live) { adding = false }
    removing?.let { (url, view) -> RemoveSheet(desk, url, view, live) { removing = null } }
}

private fun sourceIcon(one: SrcItem): Int = when (one.icon) {
    "branch" -> R.drawable.ic_git_branch
    "folder" -> R.drawable.ic_folder
    "puzzle" -> R.drawable.ic_plug
    else -> R.drawable.ic_globe
}

/** 一个来源：里面有什么；没读成的是原因。 */
@Composable
private fun SourceLine(one: SrcItem, onClick: () -> Unit) {
    val bad = one.error.isNotEmpty()
    RowItem(
        one.name,
        sub = one.error.ifEmpty { listOf(one.line, one.note).filled() },
        subLines = 3,
        subColor = if (bad) kuai.bad else null,
        icon = sourceIcon(one),
        onClick = onClick,
    ) { Ico(R.drawable.ic_chevron_right, kuai.dim, 16.dp) }
}

/** 添加：填地址，或者主机上的文件夹；要登录的目录、网站填一个请求头。没加成的原因写在下面，填的留着。 */
@Composable
private fun AddSheet(desk: SourceDesk, live: Boolean, onDismiss: () -> Unit) {
    val scope = rememberCoroutineScope()
    var url by remember { mutableStateOf("") }
    var header by remember { mutableStateOf("") }
    var value by remember { mutableStateOf("") }
    var folded by remember { mutableStateOf(true) }
    var busy by remember { mutableStateOf(false) }
    var bad by remember { mutableStateOf<String?>(null) }
    Sheet({ if (!busy) onDismiss() }, stringResource(R.string.source_add), scroll = true) {
        Column(Modifier.padding(horizontal = EDGE)) {
            FormField(
                stringResource(R.string.source),
                url,
                {
                    if (!busy) url = it
                    bad = null
                },
                hint = stringResource(R.string.source_hint),
                note = stringResource(R.string.source_kinds),
            )
        }
        ErrorLine(bad)
        if (folded) {
            RowItem(stringResource(R.string.mcp_headers), onClick = { folded = false }) { Ico(R.drawable.ic_chevron_down, kuai.dim, 16.dp) }
        } else {
            Column(Modifier.padding(horizontal = EDGE)) {
                FormField(stringResource(R.string.mcp_headers), header, { if (!busy) header = it }, hint = stringResource(R.string.mcp_header_hint))
                FormField(stringResource(R.string.mcp_value), value, { if (!busy) value = it }, secret = true)
            }
        }
        Btns {
            Btn(stringResource(R.string.cancel), Modifier.weight(1f), enabled = !busy, onClick = onDismiss)
            Btn(stringResource(R.string.add), Modifier.weight(1f), Kind.MAIN, enabled = live && url.isNotBlank(), busy = busy) {
                busy = true
                bad = null
                scope.launch {
                    val name = header.trim()
                    bad = desk.tried { desk.core.sourceAdd(desk.host, url.trim(), name, if (name.isEmpty()) "" else value, false) }
                    busy = false
                    if (bad == null) onDismiss()
                }
            }
        }
    }
}

@Composable
private fun RemoveSheet(desk: SourceDesk, url: String, view: SrcRemoval, live: Boolean, onDismiss: () -> Unit) {
    val scope = rememberCoroutineScope()
    var also by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var bad by remember { mutableStateOf<String?>(null) }
    Sheet({ if (!busy) onDismiss() }, view.title, scroll = true) {
        SheetText(view.body)
        if (view.also.isNotEmpty()) SwitchRow(view.also, also, enabled = !busy) { also = it }
        ErrorLine(bad)
        Btns {
            Btn(stringResource(R.string.cancel), Modifier.weight(1f), enabled = !busy, onClick = onDismiss)
            Btn(stringResource(R.string.remove), Modifier.weight(1f), Kind.BAD, enabled = live, busy = busy) {
                busy = true
                bad = null
                scope.launch {
                    bad = desk.tried { desk.core.sourceRemove(desk.host, url, also) }
                    busy = false
                    if (bad == null) onDismiss()
                }
            }
        }
    }
}

// ---------------- 按来源分的几段 ----------------

/** 停手多久（毫秒）才去问 */
private const val PAUSE = 300L

/** 添加页问到的：一个来源问一次、一起问，回来一个画一次。离开添加页才不要。[mcp]：添加 MCP 的，不然是技能的。 */
@Stable
internal class SourceShelf(private val core: Core, private val host: String, private val mcp: Boolean, private val scope: CoroutineScope) {
    var sources by mutableStateOf<String?>(null)
        private set
    var error by mutableStateOf<String?>(null)
        private set
    /** 停手以后的词；几处找点了的是哪一个也照它 */
    var query by mutableStateOf("")
    /** 只看哪个来源；空的是全部 */
    var picked by mutableStateOf("")

    /** 问到的，照问的记着：换了词的旧回答用不上，换回来不用再问 */
    private val got = mutableStateMapOf<String, String>()
    private val flying = mutableSetOf<String>()
    /** 下一页没取成的原因 */
    var missed by mutableStateOf<String?>(null)
        private set

    /** 旧版主机没有名单：只有「常用」。 */
    suspend fun load() = call { if (core.canSources(host)) core.sourceList(host, false) else "[]" }.fold({
        sources = it
        error = null
    }, { error = it.reason() })

    fun asks(): List<String> = sources?.let { sourceAsks(mcp, it, query, picked) }.orEmpty()

    /** 现在要看的、问到了的。 */
    fun answers(): List<String> = asks().mapNotNull { got[it] }

    fun page(have: String) = sourcePage(mcp, sources.orEmpty(), answers(), query, picked, have)

    /** 还没问的都问；[again]：断开时没问成的也再问。 */
    fun send(again: Boolean) {
        if (again) got.filterValues { JSONObject(it).getJSONObject("items").optString("error").isNotEmpty() }.keys.forEach(got::remove)
        asks().filter { it !in got }.forEach { ask(it, it) }
    }

    fun retry(url: String) {
        val ask = askOf(url) ?: return
        got.remove(ask)
        ask(ask, JSONObject(ask).put("refresh", true).toString())
    }

    private fun askOf(url: String) = asks().firstOrNull { JSONObject(it).getString("url") == url }

    private fun ask(key: String, ask: String) {
        if (!flying.add(key)) return
        scope.launch {
            call { core.sourceItems(host, ask, "") }.onSuccess { got[key] = it }
            flying -= key
        }
    }

    /** 列到底了：接着取下一页。 */
    fun more(section: SrcSection) {
        val ask = askOf(section.id) ?: return
        if (!flying.add(ask)) return
        missed = null
        scope.launch {
            call { core.sourceItems(host, ask, section.next) }.onSuccess { more ->
                val why = JSONObject(more).getJSONObject("items").optString("error")
                if (why.isEmpty()) got[ask] = sourceMore(got[ask] ?: return@onSuccess, more) else missed = why
            }
            flying -= ask
        }
    }
}

/** 几段：[typed] 是搜的词，[have] 是主机回的那一份（写「已安装」照它），[rest] 是没在搜、看着「全部」时接在后面的。 */
@Composable
internal fun ShelfList(
    shelf: SourceShelf,
    typed: String,
    have: String,
    live: Boolean,
    scroll: ScrollState,
    rest: (@Composable () -> Unit)? = null,
    line: @Composable (SrcRow) -> Unit,
) {
    LaunchedEffect(shelf, typed) {
        if (typed.isNotEmpty()) delay(PAUSE)
        shelf.query = typed
    }
    LaunchedEffect(shelf, live) {
        if (!live) return@LaunchedEffect
        shelf.load()
        shelf.send(again = true)
    }
    LaunchedEffect(shelf, live, shelf.sources, shelf.query, shelf.picked) { if (live) shelf.send(again = false) }
    if (shelf.sources == null) {
        ErrorLine(shelf.error)
        if (shelf.error == null && live) Waiting(stringResource(R.string.reading))
        return
    }
    val page = remember(shelf.sources, shelf.answers(), shelf.query, shelf.picked, have) { shelf.page(have) }
    val now = page.tabs.firstOrNull { it.on }?.id.orEmpty()
    if (page.tabs.isNotEmpty()) {
        SlideStrip(page.tabs.map { StripItem(it.id, it.name, it.count.toIntOrNull()) }, now, stringResource(R.string.source), Modifier.padding(horizontal = 18.dp)) { shelf.picked = it }
    }
    page.sections.forEach { section ->
        SectionLabel(
            section.title,
            note = if (section.warn) "" else section.note,
            trail = if (section.more.isEmpty()) null else ({ TextLink(section.more) { shelf.picked = section.id } }),
        )
        if (section.warn) Notice(R.drawable.ic_triangle_alert, section.note) { TextLink(stringResource(R.string.retry), enabled = live) { shelf.retry(section.id) } }
        if (section.busy) Notice(0, stringResource(if (shelf.query.isEmpty()) R.string.reading else R.string.searching), spin = true)
        section.rows.forEach { line(it) }
        if (section.next.isNotEmpty()) More(shelf, section, live, scroll)
    }
    val tail = rest.takeIf { shelf.query.isEmpty() && now.isEmpty() }
    if (page.empty.isNotEmpty() && tail == null) {
        Notice(R.drawable.ic_search, page.empty, kuai.dim) { if (page.elsewhere.isNotEmpty()) TextLink(page.elsewhere) { shelf.picked = "" } }
    }
    tail?.invoke()
}

/** 还有下一页：滚到底就取；没取成的写原因、给「重试」。 */
@Composable
private fun More(shelf: SourceShelf, section: SrcSection, live: Boolean, scroll: ScrollState) {
    LaunchedEffect(section.next, live) {
        if (!live) return@LaunchedEffect
        snapshotFlow { scroll.maxValue != Int.MAX_VALUE && scroll.value >= scroll.maxValue - NEAR }.first { it }
        shelf.more(section)
    }
    val missed = shelf.missed
    if (missed == null) Notice(0, stringResource(R.string.reading), spin = true)
    else Notice(R.drawable.ic_triangle_alert, missed) { TextLink(stringResource(R.string.retry), enabled = live) { shelf.more(section) } }
}

/** 离底多近（像素）就算到底了 */
private const val NEAR = 400

/** 来源里的一行：点了添加；不能点的写原因。[site]：项目的网页，不能自动添加的给它。 */
@Composable
internal fun ShelfRow(row: SrcRow, busy: Boolean, enabled: Boolean, onSite: (() -> Unit)? = null, onAdd: () -> Unit) {
    val add = if (row.able && enabled) onAdd else null
    RowItem(
        row.name,
        sub = listOf(row.about, row.at).filled("\n"),
        subLines = 4,
        lead = { MarkTile(row.mark) },
        onClick = add ?: onSite,
    ) {
        when {
            busy -> Sticks(20.dp)
            row.able -> TextLink(row.act, enabled = enabled, onClick = onAdd)
            onSite != null -> Ico(R.drawable.ic_external_link, kuai.mute, 18.dp)
            else -> Tail(row.act)
        }
    }
}
