package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.Kuai
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.CopyHost
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.FieldFrom
import io.github.finmoor.kuai.core.HostStatus
import io.github.finmoor.kuai.core.PluginLine
import io.github.finmoor.kuai.core.PluginList
import io.github.finmoor.kuai.core.PluginSettings
import io.github.finmoor.kuai.core.ProgramLine
import io.github.finmoor.kuai.core.RemoveAsk
import io.github.finmoor.kuai.core.SessionProvider
import io.github.finmoor.kuai.core.storeLayouts
import io.github.finmoor.kuai.front.InstalledRow
import io.github.finmoor.kuai.front.InstalledView
import io.github.finmoor.kuai.front.StorePick
import io.github.finmoor.kuai.front.SyncOdd
import io.github.finmoor.kuai.front.Tool
import kotlinx.coroutines.launch

/**
 * 主机页 →「AI 程序」（同电脑版「管理此主机」的那一页）：各家程序的版本、登录状态和提供方。有第二个候选时
 * 点「提供方」改整家由谁提供；各组由谁提供只看，在电脑版、网页里改。`point`：从对话的「更换提供方」来的，
 * 滚到这家、标出「画面和操作」那一组。
 */
@Composable
fun ProgramsScreen(core: Core, host: String, point: String? = null, onBack: () -> Unit) {
    BackHandler(onBack = onBack)
    val p = kuai
    val scope = rememberCoroutineScope()
    var lines by remember { mutableStateOf<List<ProgramLine>?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    // 改提供方没成的原因：重新读一遍不清掉它
    var failed by remember { mutableStateOf<String?>(null) }
    var picking by remember { mutableStateOf<ProgramLine?>(null) }
    suspend fun load(refresh: Boolean) {
        call { core.programs(host, refresh) }.fold({ lines = it; error = null }, { error = it.reason() })
    }
    LaunchedEffect(host) { load(false) }
    Page(head = { TopBar(stringResource(R.string.ai_programs), onBack) }) { pad ->
        Rolling(pad) {
            ErrorLine(error)
            ErrorLine(failed)
            if (lines == null && error == null) Waiting(stringResource(R.string.checking))
            lines?.forEachIndexed { index, line ->
                if (index > 0) Spacer(Modifier.height(20.dp))
                val version = when {
                    line.version.isEmpty() -> stringResource(R.string.not_installed)
                    line.latest.isEmpty() -> line.version
                    else -> "${line.version} → ${line.latest}"
                }
                RowItem(line.name, lead = { ToolIco(Tool.Program(line.id), 20.dp) }) { Tail(version) }
                if (line.login.isNotEmpty()) {
                    val yes = line.login == "yes"
                    Field(
                        stringResource(R.string.sign_in_state),
                        stringResource(if (yes) R.string.signed_in else R.string.not_signed_in),
                        note = line.who.ifEmpty { null },
                        color = if (yes) null else p.wait,
                    )
                }
                if (line.provider.isEmpty()) return@forEachIndexed
                if (line.choice != null) {
                    ValueRow(stringResource(R.string.provider), line.provider) { picking = line }
                } else {
                    Field(stringResource(R.string.provider), line.provider)
                }
                // 各组由谁提供：只看
                line.groups.forEach { group ->
                    val marked = line.id == point && group.group == "screen"
                    val view = remember { BringIntoViewRequester() }
                    if (marked) LaunchedEffect(Unit) { view.bringIntoView() }
                    Box(
                        Modifier
                            .bringIntoViewRequester(view)
                            .padding(horizontal = 10.dp)
                            .background(if (marked) p.sel else Color.Transparent, RoundedCornerShape(15.dp))
                            .outdent(10.dp),
                    ) { Field(group.label, group.by.ifEmpty { group.missing }, color = if (group.by.isEmpty()) p.wait else null) }
                }
            }
        }
    }
    picking?.let { line ->
        val choice = line.choice ?: return@let
        PickSheet(stringResource(R.string.provider_of, line.name), onDismiss = { picking = null }) {
            choice.options.forEach { option ->
                PickLine(option.label, on = option.value == choice.picked) {
                    picking = null
                    failed = null
                    scope.launch {
                        call { core.pickProvider(host, line.id, option.value) }.onFailure { failed = it.reason() }
                        load(false)
                    }
                }
            }
        }
    }
}

/**
 * 主机页 →「插件」（同电脑版「管理此主机」的那一页）：此主机上装着的插件，和能装的「插件库」。点一个看介绍。
 * `name`：从另一台复制过来的，标题写上是哪台。[open]：直接打开插件库里的这一个，看完就返回。`library`：先看插件库。
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun PluginsScreen(core: Core, host: String, name: String? = null, open: String? = null, library: Boolean = false, onBack: () -> Unit) {
    val p = kuai
    val scope = rememberCoroutineScope()
    val store = remember(host) { core.pluginStore(host) }
    DisposableEffect(store) { onDispose { store.close() } }
    val feed = remember(host) { StoreFeed() }
    val turn by feed.turn.collectAsState()
    val list = remember(turn) { store.installed() }
    val acts = remember(store) { PluginActs(core, host, store, scope) }
    val app = LocalContext.current.applicationContext as Kuai
    val hosts by app.board.hosts.collectAsState()
    val live = hosts?.firstOrNull { it.id == host }?.status is HostStatus.Connected
    // 正在按别的主机装的、没装上的，和「复制到…」用不用
    val shared = rememberSync(core, host, live).plugins
    // 在下面几处 return 之前：从介绍、设置、「前往启用」回来还在原处
    val scroll = rememberScrollState()
    val found = rememberLazyListState()
    var browsing by rememberSaveable { mutableStateOf(library || open != null) }
    var query by rememberSaveable { mutableStateOf("") }
    var tag by rememberSaveable { mutableStateOf("") }
    // 「已安装」选着的用途
    var mine by rememberSaveable { mutableStateOf("") }
    var source by rememberSaveable { mutableStateOf("") }
    var sources by rememberSaveable { mutableStateOf(false) }
    val sourceActs = remember(store) { SourceActs(store, scope) }
    val shots = remember(store) { PluginShots(store) }
    var layout by remember { mutableStateOf(app.pluginLayout) }

    /** 正在勾选几个一起装、启用 */
    var choosing by remember(store) { mutableStateOf(false) }
    var intro by rememberSaveable { mutableStateOf(open) }

    /** 看的是哪个插件源里的；空的先看装着的 */
    var introFrom by rememberSaveable { mutableStateOf("") }
    var more by remember { mutableStateOf<PluginLine?>(null) }
    var menu by remember { mutableStateOf(false) }
    var logging by rememberSaveable { mutableStateOf<String?>(null) }
    // 「前往启用」：复制到的那台的插件页
    var there by remember { mutableStateOf<CopyHost?>(null) }
    fun read(now: Boolean) {
        scope.launch { call { store.read(now) } }
    }
    acts.setting?.let { line ->
        val ask = line.settings ?: return@let
        return PluginSettingsScreen(core, host, line.name, ask, onBack = { acts.setting = null }) { acts.setting = null }
    }
    there?.let { to -> return PluginsScreen(core, to.host, to.name) { there = null } }
    logging?.let { return PluginLogScreen(core, host, it, live) { logging = null } }
    // 进来、从那几页回来、重连上都再读一遍：可能装过、改过
    // 别的主机上装的、改的同步过来，也再读
    val synced = syncTurn(host)
    LaunchedEffect(store, live, synced) {
        store.watch(feed)
        if (live) call { store.refresh() }.onFailure { acts.error = it.reason() }
    }
    LaunchedEffect(live) { if (live) shots.all.turn++ }
    LaunchedEffect(store, live, browsing, intro) { if (live && (browsing || intro != null)) call { store.read(false) } }

    val shown = intro
    if (sources) {
        SourcesScreen(sourceActs, turn, hosts?.firstOrNull { it.id == host }?.name.orEmpty(), live, { read(true) }) { sources = false }
    } else if (shown != null) {
        IntroScreen(store, turn, shown, introFrom, live, acts, shots, onMore = { more = it }) {
            acts.error = null
            if (open != null) onBack() else intro = null
        }
    } else {
        val picked = remember(turn, query, mine) { store.installedView(query, mine) }
        val bar = remember(turn, query, tag, source, mine, browsing) { if (browsing) store.view(query, tag, source, zoneMinutes())?.bar else picked?.bar }
        val leave = {
            store.unpick()
            choosing = false
        }
        // 都做完了，没有剩下勾着的
        val done = { if (store.batchConfirm() == null && store.installedView("", "")?.bar == null) choosing = false }
        BackHandler { if (choosing) leave() else onBack() }
        val typing = WindowInsets.isImeVisible
        Page(
            head = {
                if (choosing) {
                    TopBar(bar?.text ?: stringResource(R.string.select_plugins), leave, close = true) {
                        if (bar != null && bar.all.isNotEmpty()) TextLink(bar.all) { store.pick(bar.rest) }
                    }
                    return@Page
                }
                TopBar(stringResource(R.string.plugins) + name?.let { " · $it" }.orEmpty(), onBack) {
                    // 「已安装」里没启用的才能勾
                    val some = !browsing && picked?.rows.orEmpty().any { it.pick.act.isNotEmpty() }
                    if (some) BarButton(R.drawable.ic_list_checks, stringResource(R.string.select_plugins)) { choosing = true }
                    if (browsing) {
                        val reading = remember(turn) { store.reading() }
                        if (reading) Sticks(20.dp)
                        storeLayouts(layout).let { all -> all.options.firstOrNull { it.id != all.now } }?.let { other ->
                            BarButton(if (other.id == "cards") R.drawable.ic_layout_grid else R.drawable.ic_list, other.label) {
                                layout = other.id
                                app.pluginLayout = other.id
                            }
                        }
                        BarButton(R.drawable.ic_ellipsis, stringResource(R.string.more)) { menu = true }
                    }
                }
            },
            foot = {
                if (bar != null && (choosing || bar.busy)) {
                    BatchFoot(bar, live && !acts.busy) { enable -> acts.batch({ store.batchStart(enable) }, done) }
                    return@Page
                }
                FootColumn {
                    if (browsing || !list?.plugins.isNullOrEmpty()) SearchField(query, stringResource(R.string.search_plugins), modifier = Modifier, glass = true) { query = it }
                    if (!typing && !choosing) {
                        FootMiddle {
                            Segments(listOf(stringResource(R.string.plugins_installed), stringResource(R.string.plugin_library)), if (browsing) 1 else 0, glass = true) {
                                browsing = it == 1
                                acts.error = null
                            }
                        }
                    }
                }
            },
        ) { pad ->
            if (browsing) {
                StoreList(
                    store,
                    turn,
                    list,
                    live,
                    found,
                    pad,
                    query,
                    tag,
                    source,
                    shots,
                    cards = storeLayouts(layout).now == "cards",
                    choosing = choosing,
                    onTag = { tag = it },
                    onSource = { source = it },
                    onRead = { read(true) },
                    onSources = { sources = true },
                    onInstall = { acts.adding = true },
                    onSettings = { name -> acts.setting = list?.plugins?.firstOrNull { it.name == name } },
                    onChoose = {
                        choosing = true
                        store.toggle(it.name, it.source)
                    },
                ) {
                    introFrom = it.source
                    intro = it.name
                }
            } else {
                val show = { name: String ->
                    introFrom = ""
                    intro = name
                }
                Rolling(pad, scroll) {
                    picked?.note?.let { note -> BatchNotice(note, { name -> acts.setting = list?.plugins?.firstOrNull { it.name == name } }) { store.batchShut() } }
                    picked?.takeIf { !list?.plugins.isNullOrEmpty() }?.let { StoreTags(it.tags, emptyList(), it.tag, "", onTag = { id -> mine = id }) }
                    Installed(core, host, list, picked, shared?.odds.orEmpty(), live, query.isBlank(), acts, choosing, onOpen = show, onMore = { more = it })
                }
            }
        }
    }
    remember(turn) { store.batchConfirm() }?.let { ask ->
        BatchSheet(ask, onDismiss = { store.batchRefuse() }) {
            acts.batch({ store.batchAgree() }) { if (store.installedView("", "")?.bar == null) choosing = false }
        }
    }
    if (menu) {
        Sheet({ menu = false }) {
            if (live) MenuRow(R.drawable.ic_list_checks, stringResource(R.string.select_plugins)) {
                menu = false
                choosing = true
            }
            MenuRow(R.drawable.ic_folder_git_2, stringResource(R.string.plugin_sources)) {
                menu = false
                sources = true
            }
            if (live) {
                MenuRow(R.drawable.ic_plus, stringResource(R.string.plugin_install)) {
                    menu = false
                    acts.adding = true
                }
                MenuRow(R.drawable.ic_refresh_cw, stringResource(R.string.refresh)) {
                    menu = false
                    read(true)
                }
            }
        }
    }
    more?.let { line ->
        Sheet({ more = null }, line.name, scroll = true) {
            if (line.source.isNotEmpty()) Text(
                line.source,
                color = p.mute,
                fontSize = 13.5.sp,
                lineHeight = 19.sp,
                fontFamily = FontFamily.Monospace,
                modifier = Modifier.padding(start = EDGE, end = EDGE, bottom = 8.dp),
            )
            PluginMenu(line, copy = line.copy && !(line.travels && shared != null), onDone = { more = null }, acts) { logging = line.name }
        }
    }
    acts.enabling?.let { line ->
        val ask = line.enable ?: return@let
        // 启用的是别人的代码：按钮不是红的，但要明确点「启用」
        Confirm(ask.title, ask.body, stringResource(R.string.enable), danger = false, onDismiss = { acts.enabling = null }) {
            acts.enabling = null
            acts.enable(line.name, ask.digest)
        }
    }
    acts.asking?.let { asking ->
        Confirm(asking.ask.title, asking.ask.body, asking.ask.button, danger = false, onDismiss = { acts.asking = null }) {
            acts.asking = null
            asking.go()
        }
    }
    acts.removing?.let { gone ->
        val ask = gone.line.remove ?: return@let
        RemoveSheet(ask, gone.closes, gone.also, onDismiss = { acts.removing = null }) { data ->
            acts.removing = null
            acts.run { store.remove(gone.line.name, data) }
        }
    }
    acts.copying?.let { line ->
        CopySheet(core, host, line.name, onDismiss = { acts.copying = null }) { to ->
            acts.copying = null
            there = to
        }
    }
    if (acts.adding) {
        InstallSheet(onDismiss = { acts.adding = false }) { source ->
            acts.adding = false
            // 装上的在「已安装」里等着确认
            browsing = false
            acts.run { store.add(source) }
        }
    }
}

/** 装着的几个，照用途、搜索的字 `picked` 列；`odds` 是和别的主机不一样的几条：正在按别的主机装的列在最后（还不知道是什么用途，
 * 没筛、没搜（`whole`）的时候才列）。 */
@Composable
private fun Installed(
    core: Core,
    host: String,
    list: PluginList?,
    picked: InstalledView?,
    odds: List<SyncOdd>,
    live: Boolean,
    whole: Boolean,
    acts: PluginActs,
    choosing: Boolean,
    onOpen: (String) -> Unit,
    onMore: (PluginLine) -> Unit,
) {
    val p = kuai
    val busy = acts.busy
    ErrorLine(acts.error)
    if (list == null) {
        if (acts.error == null) Waiting(stringResource(if (live) R.string.reading else R.string.host_not_connected))
        return
    }
    val of = odds.filter { it.key.startsWith(PLUGIN_KEY) && it.act != "join" }.associateBy { it.key.removePrefix(PLUGIN_KEY) }
    val retry = { odd: SyncOdd -> acts.run { core.syncRetry(host, odd.key, odd.seen) } }
    val lines = picked?.rows?.mapNotNull { row -> list.plugins.firstOrNull { it.name == row.name }?.let { it to row } } ?: list.plugins.map { it to null }
    if (picked?.empty?.isNotEmpty() == true) Blank(R.drawable.ic_search, picked.empty)
    lines.forEach { (line, row) ->
        val pick = row?.pick?.takeIf { choosing }
        val open = { if (pick == null) onOpen(line.name) else if (pick.act.isNotEmpty()) acts.store.toggle(line.name, "") }
        InstalledLine(line, row, pick, of[line.name], live && !busy, onRetry = retry, onOpen = open) { if (pick == null) onMore(line) }
    }
    if (choosing) return
    if (whole && picked?.tag.isNullOrEmpty()) of.filterKeys { name -> list.plugins.none { it.name == name } }.values.forEach { odd ->
        val bad = odd.act == "retry"
        RowItem(odd.name, icon = R.drawable.ic_package, sub = if (bad) odd.text else "", subLines = 4, subColor = p.bad) {
            if (bad) TextLink(stringResource(R.string.retry), enabled = live && !busy) { retry(odd) } else Doing(odd.text)
        }
    }
    Spacer(Modifier.height(18.dp))
    RowItem(stringResource(R.string.plugin_install), icon = R.drawable.ic_plus, enabled = live && !busy, onClick = { acts.adding = true })
    RowItem(
        stringResource(R.string.check_updates),
        icon = R.drawable.ic_refresh_cw,
        enabled = live && !busy,
        onClick = { acts.run { acts.store.outdated() } },
    ) { if (busy) Sticks(20.dp) }
}

/** 正在做：是什么，后面是筷子。 */
@Composable
private fun Doing(text: String) {
    Tail(text)
    Sticks(20.dp)
}

/** 一个装着的插件：名称，下面是版本、出了什么问题；右边是新版本、状态（启用着的不写）。点开看介绍（内置的没有，打开菜单），按住是菜单。
 * `odd`：正在换成别的主机上的，或者没换成。`row`：批量做到它、没成的原因；`pick`：正在勾选，点了是勾上。 */
@Composable
private fun InstalledLine(line: PluginLine, row: InstalledRow?, pick: StorePick?, odd: SyncOdd?, on: Boolean, onRetry: (SyncOdd) -> Unit, onOpen: () -> Unit, onMore: () -> Unit) {
    val p = kuai
    val about = listOf(line.version, line.program, line.groups, line.resident).filter { it.isNotEmpty() }.joinToString(" · ")
    val undone = odd?.takeIf { it.act == "retry" }
    val lost = line.failed.ifEmpty { row?.failed.orEmpty() }
    val note = lost.ifEmpty { undone?.text ?: line.note }
    val bad = lost.isNotEmpty() || undone != null || line.tone == "bad"
    val doing = row?.doing.orEmpty().ifEmpty { line.working }.ifEmpty { odd?.takeIf { it.act == "wait" }?.text.orEmpty() }
    Column(Modifier.fillMaxWidth().rowTap(on || line.intro, onLong = onMore, onClick = if (line.intro || pick != null) onOpen else onMore)) {
        // 停用的：能启用，没有别的问题
        val icon = PLUGIN_ICONS[line.icon] ?: R.drawable.ic_package
        val off = if (pick != null) pick.act.isEmpty() else line.enable != null && line.tone.isEmpty()
        val lead: @Composable () -> Unit = {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(14.dp)) {
                pick?.let { PickMark(it) }
                Ico(icon, if (off) p.dim else p.ico, 20.dp)
            }
        }
        RowItem(line.name, icon = icon, lead = lead.takeIf { pick != null }, sub = about, subLines = 2, off = off, on = pick?.on == true) {
            if (doing.isNotEmpty()) {
                Doing(doing)
            } else if (undone != null) {
                TextLink(stringResource(R.string.retry), enabled = on) { onRetry(undone) }
            } else {
                Tail(line.newer.ifEmpty { line.state.takeIf { line.tone != "ok" }.orEmpty() }, if (line.newer.isNotEmpty()) p.fg else toneColor(line.tone))
            }
        }
        if (note.isNotEmpty()) {
            Text(
                note,
                color = if (bad) p.bad else p.mute,
                fontSize = 13.5.sp,
                lineHeight = 19.sp,
                modifier = Modifier.padding(start = EDGE + 36.dp, end = EDGE, bottom = 8.dp),
            )
        }
    }
}

/** 一个插件的「⋯」、按住它时的菜单：做得了的都在这。`copy`：能「复制到…」（自己同步着的不用）。 */
@Composable
private fun PluginMenu(line: PluginLine, copy: Boolean, onDone: () -> Unit, acts: PluginActs, onLog: () -> Unit) {
    val pick = { run: () -> Unit ->
        onDone()
        run()
    }
    line.enable?.let { ask -> MenuRow(R.drawable.ic_play, ask.label) { pick { acts.turnOn(line) } } }
    if (line.update) MenuRow(R.drawable.ic_circle_arrow_up, stringResource(R.string.update_now), trail = line.newer) { pick { acts.update(line.name) } }
    if (line.settings != null) MenuRow(R.drawable.ic_settings, stringResource(R.string.settings)) { pick { acts.setting = line } }
    if (line.disable) MenuRow(R.drawable.ic_power, stringResource(R.string.disable)) { pick { acts.disable(line.name) } }
    MenuRow(R.drawable.ic_file_text, stringResource(R.string.view_log)) { pick(onLog) }
    if (copy) MenuRow(R.drawable.ic_copy, stringResource(R.string.copy_to)) { pick { acts.copying = line } }
    if (line.remove != null) {
        MenuSep()
        MenuRow(R.drawable.ic_trash, stringResource(R.string.uninstall), danger = true) { pick { acts.remove(line) } }
    }
}

/** 插件的设置：清单里声明的几样，一栏一行；存下后插件下次用到时照新的起。 */
@Composable
internal fun PluginSettingsScreen(core: Core, host: String, name: String, ask: PluginSettings, onBack: () -> Unit, onSaved: (PluginList) -> Unit) {
    BackHandler(onBack = onBack)
    val scope = rememberCoroutineScope()
    val side = remember {
        // 自己就是密钥来源的，它的密码不能再写成引用
        FormSide(core, host, FieldFrom(name, "setting", ""), refs = core.secretSources(host).none { it.plugin == name })
    }
    var typed by remember { mutableStateOf(typedOf(ask.cells)) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    // 存下以后插件照新的起，正开着的要断
    var closes by remember { mutableStateOf("") }
    LaunchedEffect(name) { closes = call { core.pluginSaves(host, name) }.getOrDefault("") }
    Page(
        head = { TopBar(ask.title, onBack, close = true) },
        foot = {
            // 出错写在按钮上面：键盘开着也看得见
            FootColumn(closes, error) {
                Btn(stringResource(R.string.save), kind = Kind.MAIN, wide = true, busy = busy) {
                    busy = true
                    scope.launch {
                        call { core.pluginConfigure(host, name, typed) }.fold(onSaved) { error = it.reason() }
                        busy = false
                    }
                }
            }
        },
    ) { pad ->
        FormBody(pad) {
            PluginForm(ask.cells, typed, side = side) {
                typed = it
                error = null
            }
        }
    }
}

/** 会话的「⋯」里：这一次运行各组由谁提供（同电脑版详情面板的「提供方」）；没有插件在做的不出。 */
@Composable
internal fun ProviderLines(core: Core, host: String, id: String) {
    var rows by remember { mutableStateOf<List<SessionProvider>>(emptyList()) }
    LaunchedEffect(id) { rows = call { core.sessionProviders(host, id) }.getOrDefault(emptyList()) }
    if (rows.isEmpty()) return
    MenuSep()
    SectionLabel(stringResource(R.string.provider), first = true)
    ProviderRows(rows)
    Spacer(Modifier.height(8.dp))
}

@Composable
internal fun ProviderRows(rows: List<SessionProvider>) {
    val p = kuai
    rows.forEach { row ->
        Row(Modifier.fillMaxWidth().padding(horizontal = EDGE, vertical = 5.dp), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Text(row.group, color = p.fg, fontSize = 14.sp)
            Text(
                listOf(row.by, row.version).filter { it.isNotEmpty() }.joinToString(" "),
                color = p.mute,
                fontSize = 14.sp,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                textAlign = TextAlign.End,
                modifier = Modifier.weight(1f),
            )
        }
    }
}

/** 「复制到…」（同电脑版）：选其他主机。复制过去是未确认的，每台那一行给「前往启用」（`onEnable`）。 */
@Composable
private fun CopySheet(core: Core, host: String, name: String, onDismiss: () -> Unit, onEnable: (CopyHost) -> Unit) {
    val p = kuai
    val scope = rememberCoroutineScope()
    var hosts by remember { mutableStateOf<List<CopyHost>?>(null) }
    val picked = remember { mutableStateMapOf<String, Boolean>() }
    // 各台的结果：正在复制是 null，成了是空的，没成是原因
    val done = remember { mutableStateMapOf<String, String?>() }
    LaunchedEffect(Unit) { hosts = call { core.pluginCopyHosts(host, name) }.getOrDefault(emptyList()) }
    val started = done.isNotEmpty()
    val chosen = hosts.orEmpty().filter { it.can && picked[it.host] == true }
    Sheet(onDismiss, stringResource(R.string.copy_plugin_title, name), scroll = true) {
        if (hosts == null) Lead(stringResource(R.string.checking))
        hosts?.forEach { one ->
            val tried = one.host in done
            val failed = done[one.host].orEmpty()
            val ok = tried && done[one.host] != null && failed.isEmpty()
            RowItem(
                one.name,
                sub = if (!tried) one.note else if (ok) stringResource(R.string.copied_plugin) else failed,
                subLines = 4,
                enabled = one.can && !started,
                onClick = if (started) null else ({ picked[one.host] = picked[one.host] != true }),
            ) {
                when {
                    ok -> TextLink(stringResource(R.string.go_enable)) { onEnable(one) }
                    tried && failed.isEmpty() -> Sticks(20.dp)
                    tried -> Ico(R.drawable.ic_triangle_alert, p.bad, 18.dp)
                    picked[one.host] == true -> Ico(R.drawable.ic_check, p.fg, 20.dp)
                }
            }
        }
        Lead(stringResource(R.string.copy_plugin_note), Modifier.padding(top = 8.dp))
        Btns {
            if (started) {
                Btn(stringResource(R.string.done), Modifier.weight(1f), onClick = onDismiss)
            } else {
                Btn(stringResource(R.string.cancel), Modifier.weight(1f), onClick = onDismiss)
                Btn(stringResource(R.string.copy), Modifier.weight(1f), Kind.MAIN, enabled = chosen.isNotEmpty()) {
                    chosen.forEach { one ->
                        done[one.host] = null
                        scope.launch {
                            call { core.pluginCopy(host, name, one.host) }.fold({ done[one.host] = "" }, { done[one.host] = it.reason() })
                        }
                    }
                }
            }
        }
    }
}

/** 卸载前的确认：会断开、关闭哪些（`closes`），删什么，别的主机跟着卸的（`also`）；它存过数据的多一个开关（默认不删）。 */
@Composable
private fun RemoveSheet(ask: RemoveAsk, closes: String, also: String, onDismiss: () -> Unit, onRemove: (Boolean) -> Unit) {
    var data by remember { mutableStateOf(false) }
    Sheet(onDismiss, ask.title, scroll = true) {
        SheetText(listOf(closes, ask.body, also).filter { it.isNotEmpty() }.joinToString("\n"))
        if (ask.data.isNotEmpty()) SwitchRow(ask.data, data) { data = it }
        Btns {
            Btn(stringResource(R.string.cancel), Modifier.weight(1f), onClick = onDismiss)
            Btn(stringResource(R.string.uninstall), Modifier.weight(1f), Kind.BAD) { onRemove(data) }
        }
    }
}

/** 「安装插件…」：填主机上的目录或 git 地址。 */
@Composable
private fun InstallSheet(onDismiss: () -> Unit, onInstall: (String) -> Unit) {
    var source by remember { mutableStateOf("") }
    Sheet(onDismiss, stringResource(R.string.plugin_install_title), scroll = true) {
        SearchField(source, stringResource(R.string.plugin_source_hint), icon = R.drawable.ic_folder_git_2, type = KeyboardType.Uri) { source = it }
        Lead(stringResource(R.string.plugin_install_note))
        Btns {
            Btn(stringResource(R.string.cancel), Modifier.weight(1f), onClick = onDismiss)
            Btn(stringResource(R.string.update_install), Modifier.weight(1f), Kind.MAIN, enabled = source.isNotBlank()) { onInstall(source.trim()) }
        }
    }
}
