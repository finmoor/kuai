package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.UriHandler
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.HostStatus
import io.github.finmoor.kuai.core.HostView
import io.github.finmoor.kuai.core.PluginLine
import io.github.finmoor.kuai.core.PluginPlaces
import io.github.finmoor.kuai.core.ViewListener
import io.github.finmoor.kuai.core.ViewState
import io.github.finmoor.kuai.core.ViewWhat
import io.github.finmoor.kuai.front.ViewBlocked
import io.github.finmoor.kuai.front.ViewItem
import io.github.finmoor.kuai.front.ViewTab
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch

// 插件的页面（清单里的 [[page]]）：首页「插件」标签列出来，一个页面占一屏。有左栏的先列左栏，点一项进内容。

/** 核心推来的样子（在 Rust 的线程上写）。 */
internal class ViewFeed : ViewListener {
    val now = MutableStateFlow(ViewState(null, false, "", false, "", true))

    /** 换到左栏的一项没成功：原因 */
    val failed = MutableStateFlow<String?>(null)

    override fun changed(now: ViewState) {
        this.now.value = now
    }

    override fun failed(reason: String) {
        failed.value = reason
    }
}

/** 首页「插件」标签：一行一个页面。 */
@Composable
internal fun PluginsTab(pages: List<ViewTab>, modifier: Modifier, onOpen: (String) -> Unit) {
    val p = kuai
    BoxWithConstraints(modifier) {
        LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(start = 12.dp + sideOf(maxWidth), end = 12.dp + sideOf(maxWidth), top = 2.dp, bottom = 24.dp)) {
            itemsIndexed(pages, key = { _, page -> page.key }) { index, page ->
                CardPart(index == 0, index == pages.lastIndex, inset = 66.dp) {
                    Row(
                        Modifier.fillMaxWidth().clickable { onOpen(page.key) }.heightIn(min = 64.dp).padding(horizontal = 14.dp, vertical = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        IconTile { PluginIcon(page.icon, "page", it) }
                        Column(Modifier.weight(1f)) {
                            Text(page.name, color = p.fg, fontSize = 15.5.sp, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            if (page.by.isNotEmpty()) Text(page.by, color = p.mute, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                        Ico(R.drawable.ic_chevron_right, p.dim, size = 18.dp)
                    }
                }
            }
            item { Spacer(Modifier.windowInsetsPadding(WindowInsets.navigationBars)) }
        }
    }
}

/** 打开着的一个页面 `page`（`插件/编号`）：插件停用了、文件变了、卸掉了时写原因。`places` 没到以前是空的。 */
@Composable
internal fun PluginPageScreen(core: Core, host: HostView, page: String, places: PluginPlaces?, desk: PluginDesk, onBack: () -> Unit) {
    // 「管理插件…」：叠着打开，关掉回到这一页
    var managing by remember { mutableStateOf(false) }
    if (managing) FullPage({ managing = false }) { PluginsScreen(core, host.id) { managing = false } }
    val links = remember(desk) { object : UriHandler { override fun openUri(uri: String) = desk.nav.openLink(uri) } }
    val tab = places?.pages?.firstOrNull { it.key == page }
    CompositionLocalProvider(LocalUriHandler provides links) {
        Column(
            Modifier
                .fillMaxSize()
                .background(kuai.bg)
                .statusBarsPadding()
                .windowInsetsPadding(WindowInsets.navigationBars.union(WindowInsets.ime)),
        ) {
            when {
                tab != null -> key(tab.key) { PageOpen(core, host, tab, desk, onManage = { managing = true }, onBack) }
                places == null || host.status !is HostStatus.Connected -> {
                    BackHandler(onBack = onBack)
                    TitleBar(host.name, null, onBack)
                    Strip(null, stringResource(R.string.term_connecting), spin = true)
                }
                else -> PageBlocked(core, host.id, page.substringBefore('/'), places, onManage = { managing = true }, onBack)
            }
        }
    }
}

/** 停用了、文件变了、卸掉了：写原因，能启用的给「启用」（先确认）。 */
@Composable
private fun PageBlocked(core: Core, host: String, plugin: String, places: PluginPlaces, onManage: () -> Unit, onBack: () -> Unit) {
    BackHandler(onBack = onBack)
    val scope = rememberCoroutineScope()
    var why by remember { mutableStateOf<ViewBlocked?>(null) }
    var line by remember { mutableStateOf<PluginLine?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var asking by remember { mutableStateOf(false) }
    LaunchedEffect(places) {
        call { core.viewBlocked(host, plugin) }.fold({ why = it }, { error = it.reason() })
        call { core.plugins(host) }.onSuccess { list -> line = list.plugins.firstOrNull { it.name == plugin } }
    }
    TitleBar(plugin, null, onBack)
    val now = why
    if (now == null) {
        error?.let { Empty(R.drawable.ic_triangle_alert, stringResource(R.string.read_failed, it)) }
        return
    }
    val ask = line?.enable
    fun enable(digest: String) {
        asking = false
        error = null
        // 启用好了主机会报多了一个页面，这里自己换成那一页
        scope.launch { call { core.pluginEnable(host, plugin, digest) }.onFailure { error = it.reason() } }
    }
    ViewNotes(
        when (now.look) {
            "changed" -> R.drawable.ic_shield_alert
            "broken" -> R.drawable.ic_triangle_alert
            else -> R.drawable.ic_unplug
        },
        now.title,
        listOfNotNull(now.text.ifEmpty { null }, error).joinToString("\n"),
        buildList {
            // 随 Kuai 提供的不用确认
            if (now.action.isNotEmpty() && ask != null) add(now.action to { if (ask.asks) asking = true else enable(ask.digest) })
            add(stringResource(R.string.manage_plugins) to onManage)
        },
    )
    if (asking && ask != null) {
        Confirm(ask.title, ask.body, stringResource(R.string.enable), danger = false, onDismiss = { asking = false }) { enable(ask.digest) }
    }
}

/** 中间的图标、标题、原因和按钮：头一个是主要的。 */
@Composable
internal fun ViewNotes(icon: Int, title: String, text: String, actions: List<Pair<String, () -> Unit>>) {
    val p = kuai
    Column(
        Modifier.fillMaxWidth().padding(horizontal = 36.dp, vertical = 56.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Box(Modifier.clip(CircleShape).background(p.surf).padding(16.dp)) { Ico(icon, p.mute, size = 36.dp) }
        Spacer(Modifier.height(16.dp))
        Text(title, color = p.fg, fontSize = 17.sp, fontWeight = FontWeight.SemiBold, textAlign = TextAlign.Center)
        if (text.isNotEmpty()) {
            Spacer(Modifier.height(4.dp))
            Text(text, color = p.mute, fontSize = 14.5.sp, lineHeight = 22.sp, textAlign = TextAlign.Center)
        }
        Spacer(Modifier.height(20.dp))
        Column(Modifier.widthIn(max = 280.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            actions.forEachIndexed { index, (label, run) ->
                if (index == 0 && actions.size > 1) AccentButton(label, onClick = run) else SecondaryButton(label, onClick = run)
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ColumnScope.PageOpen(core: Core, host: HostView, tab: ViewTab, desk: PluginDesk, onManage: () -> Unit, onBack: () -> Unit) {
    // 选着左栏的哪一项；有左栏的，看的是左栏还是内容
    var item by rememberSaveable { mutableStateOf("") }
    var inside by rememberSaveable { mutableStateOf(false) }
    val feed = remember { ViewFeed() }
    val handle = remember { core.openView(host.id, ViewWhat.Page(tab.key), item, feed) }
    DisposableEffect(handle) { onDispose { handle.close() } }
    val state by feed.now.collectAsState()
    val failed by feed.failed.collectAsState()
    LaunchedEffect(failed) {
        desk.say(failed ?: return@LaunchedEffect, bad = true)
        feed.failed.value = null
    }
    val drawn = state.drawn
    LaunchedEffect(state.chosen) { if (state.chosen.isNotEmpty()) item = state.chosen }
    val ui = remember(handle, drawn?.item) { ViewUi(handle, desk) }
    val side = drawn?.side.orEmpty()
    val listing = side.isNotEmpty() && !inside
    var turn by remember { mutableIntStateOf(0) }
    var webUrl by remember { mutableStateOf("") }
    var menu by remember { mutableStateOf(false) }
    val back = { if (side.isNotEmpty() && inside) inside = false else onBack() }
    BackHandler(onBack = back)

    val chosen = remember(side, state.chosen) { find(side, state.chosen) }
    val title = when {
        listing || drawn == null -> tab.name
        state.moving -> chosen?.text ?: tab.name
        else -> drawn.title.ifEmpty { chosen?.text ?: tab.name }
    }
    TitleBar(title, tab.name.takeIf { it != title }, back) {
        if (drawn?.web != null && !listing && state.error.isEmpty()) {
            BarButton(R.drawable.ic_refresh_cw, stringResource(R.string.reload)) { turn++ }
            BarButton(R.drawable.ic_ellipsis_vertical, stringResource(R.string.more)) { menu = true }
        }
    }
    if (drawn != null && state.lost) Strip(null, stringResource(R.string.term_connecting), spin = true)
    Box(Modifier.weight(1f).fillMaxWidth()) {
        when {
            state.error.isNotEmpty() -> OpenFailed(core, host.id, tab, state.error, live = !state.lost, onManage) { handle.retry() }
            drawn == null -> Waiting(if (state.lost) stringResource(R.string.term_connecting) else stringResource(R.string.plugin_starting, tab.plugin))
            listing -> SideList(side, state.ready) {
                handle.select(it)
                inside = true
            }
            // 换到的那一项还没来：不画上一项的
            state.moving -> Waiting(stringResource(R.string.reading))
            drawn.terminal.isNotEmpty() -> key(drawn.terminal) { TerminalBody(core, host.id, drawn.terminal, files = false) }
            drawn.web != null -> PluginWeb(core, host.id, drawn.view, drawn.web!!, turn, { webUrl = it }) { turn++ }
            else -> key(drawn.item) {
                BoxWithConstraints(Modifier.fillMaxSize()) {
                    val edge = 16.dp + sideOf(maxWidth)
                    if (drawn.blocks.isEmpty()) {
                        Text(
                            stringResource(R.string.no_content),
                            color = kuai.mute,
                            fontSize = 14.5.sp,
                            modifier = Modifier.align(Alignment.Center),
                        )
                    }
                    ViewBlocks(ui, drawn.blocks, state.ready, Modifier.fillMaxSize(), rememberLazyListState(), PaddingValues(start = edge, end = edge, bottom = 24.dp))
                }
            }
        }
    }
    if (drawn != null && !listing && !state.moving && state.error.isEmpty()) {
        if (drawn.attempt > 0u) Strip(null, stringResource(R.string.plugin_restarting), spin = true, trailing = drawn.trying)
        // 键盘开着时收起，留给正在填的
        if (drawn.buttons.isNotEmpty() && !WindowInsets.isImeVisible) {
            Box(Modifier.wide().alpha(if (state.ready) 1f else 0.5f).padding(start = 16.dp, end = 16.dp, top = 10.dp, bottom = 12.dp)) {
                ButtonRows(drawn.buttons.sortedBy { it.style == "primary" }, ui, state.ready, height = 52.dp)
            }
        }
    }
    ui.Overlays(state.ready)
    if (menu) {
        val context = LocalContext.current
        Sheet({ menu = false }) {
            if (webUrl.isNotEmpty()) {
                MenuRow(R.drawable.ic_external_link, stringResource(R.string.open_in_browser)) {
                    menu = false
                    openUrl(context, webUrl)
                }
            }
            MenuRow(R.drawable.ic_package, stringResource(R.string.manage_plugins)) {
                menu = false
                onManage()
            }
        }
    }
}

private fun find(items: List<ViewItem>, id: String): ViewItem? {
    for (item in items) {
        if (item.id == id && id.isNotEmpty()) return item
        find(item.children, id)?.let { return it }
    }
    return null
}

/** 转圈和一句话：快的时候不闪一下。 */
@Composable
internal fun Waiting(text: String) {
    var shown by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) {
        delay(300)
        shown = true
    }
    if (!shown) return
    Column(Modifier.fillMaxWidth().padding(horizontal = 36.dp, vertical = 72.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        Spinner(22.dp)
        Spacer(Modifier.height(14.dp))
        Text(text, color = kuai.mute, fontSize = 14.5.sp, textAlign = TextAlign.Center)
    }
}

/** 没打开：起不来，或者插件说为什么（多半是还没填设置）。 */
@Composable
private fun OpenFailed(core: Core, host: String, tab: ViewTab, why: String, live: Boolean, onManage: () -> Unit, onRetry: () -> Unit) {
    var line by remember { mutableStateOf<PluginLine?>(null) }
    var setting by remember { mutableStateOf(false) }
    var logging by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) { call { core.plugins(host) }.onSuccess { list -> line = list.plugins.firstOrNull { it.name == tab.plugin } } }
    ViewNotes(
        R.drawable.ic_triangle_alert,
        stringResource(R.string.view_failed, tab.name),
        why,
        buildList {
            add(stringResource(R.string.retry) to onRetry)
            if (line?.settings != null) add(stringResource(R.string.plugin_settings) to { setting = true })
            add(stringResource(R.string.view_log) to { logging = true })
            add(stringResource(R.string.manage_plugins) to onManage)
        },
    )
    val ask = line?.settings
    if (setting && ask != null) {
        val close = {
            setting = false
            onRetry()
        }
        FullPage(close) { PluginSettingsScreen(core, host, tab.plugin, ask, onBack = close) { close() } }
    }
    if (logging) {
        val close = { logging = false }
        FullPage(close) { PluginLogScreen(core, host, tab.plugin, live, close) }
    }
}

/** 左栏摊成一行行：第几层、是不是这一段（卡片）的头一行、末一行。 */
private class SideLine(val item: ViewItem, val depth: Int, val head: String, val first: Boolean, val last: Boolean)

private fun sideLines(items: List<ViewItem>, shut: Set<String>): List<SideLine> {
    val flat = ArrayList<Pair<ViewItem, Int>>()
    fun add(item: ViewItem, depth: Int) {
        flat.add(item to depth)
        if (item.key !in shut) item.children.forEach { add(it, depth + 1) }
    }
    items.forEach { add(it, 0) }
    return flat.mapIndexed { index, (item, depth) ->
        SideLine(item, depth, item.head, index == 0 || item.head.isNotEmpty(), flat.getOrNull(index + 1)?.first?.head?.isNotEmpty() ?: true)
    }
}

/** 左栏单独一屏：带小标题的一段一张卡片，下级缩进；带下级的右边能收起。 */
@Composable
private fun SideList(side: List<ViewItem>, live: Boolean, onPick: (String) -> Unit) {
    val shut = remember { mutableStateMapOf<String, Boolean>() }
    val lines = sideLines(side, shut.filterValues { it }.keys)
    BoxWithConstraints(Modifier.fillMaxSize().alpha(if (live) 1f else 0.5f)) {
        val edge = 12.dp + sideOf(maxWidth)
        LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(start = edge, end = edge, bottom = 24.dp)) {
            itemsIndexed(lines) { index, line ->
                if (line.head.isNotEmpty()) {
                    Text(
                        line.head,
                        color = kuai.mute,
                        fontSize = 13.sp,
                        fontWeight = FontWeight.SemiBold,
                        modifier = Modifier.padding(start = 8.dp, top = if (index == 0) 10.dp else 20.dp, bottom = 8.dp),
                    )
                } else if (line.first) {
                    Spacer(Modifier.height(if (index == 0) 4.dp else 14.dp))
                }
                CardPart(line.first, line.last, inset = 57.dp) {
                    SideRow(line, live, shut[line.item.key] == true, onToggle = { shut[line.item.key] = shut[line.item.key] != true }) { onPick(line.item.id) }
                }
            }
        }
    }
}

@Composable
private fun SideRow(line: SideLine, live: Boolean, shut: Boolean, onToggle: () -> Unit, onPick: () -> Unit) {
    val p = kuai
    val item = line.item
    val parent = item.children.isNotEmpty()
    // 自己没有内容、只有下级的：点了收起、展开
    val opens = item.id.isNotEmpty()
    Row(
        Modifier
            .fillMaxWidth()
            .clickable(enabled = live && (opens || parent), onClick = if (opens) onPick else onToggle)
            .heightIn(min = 52.dp)
            .padding(start = 14.dp + INDENT * line.depth.coerceAtMost(6), end = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(11.dp),
    ) {
        if (item.icon.isNotEmpty()) {
            IconTile(32.dp) { Ico(PLUGIN_ICONS[item.icon] ?: R.drawable.ic_package, it, size = 17.dp) }
        } else {
            Box(Modifier.size(32.dp), contentAlignment = Alignment.Center) { StatusDot(item.status, item.state) }
        }
        Text(
            item.text,
            color = p.fg,
            fontSize = 15.5.sp,
            fontWeight = FontWeight.Medium,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f).padding(vertical = 8.dp),
        )
        if (item.icon.isNotEmpty()) StatusDot(item.status, item.state)
        if (item.detail.isNotEmpty()) {
            Text(item.detail, color = p.dim, fontSize = 12.5.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.widthIn(max = 120.dp))
        }
        if (parent) {
            val label = stringResource(if (shut) R.string.expand else R.string.collapse)
            Box(
                Modifier.size(40.dp).clip(CircleShape).clickable(onClick = onToggle).semantics { contentDescription = label },
                contentAlignment = Alignment.Center,
            ) { Ico(if (shut) R.drawable.ic_chevron_right else R.drawable.ic_chevron_down, p.dim, size = 18.dp) }
        } else {
            Box(Modifier.size(width = 26.dp, height = 40.dp), contentAlignment = Alignment.Center) { Ico(R.drawable.ic_chevron_right, p.dim, size = 18.dp) }
        }
    }
}

private val INDENT: Dp = 14.dp
