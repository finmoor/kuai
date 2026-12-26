package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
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
    Column(Modifier.fillMaxSize().background(p.bg).statusBarsPadding()) {
        TopBar(stringResource(R.string.ai_programs), onBack)
        Column(Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState())) {
            Column(Modifier.wide()) {
                if (lines == null && error == null) {
                    Lead(stringResource(R.string.checking))
                }
                ErrorLine(error)
                ErrorLine(failed)
                lines?.forEach { line ->
                    Spacer(Modifier.height(16.dp))
                    val version = when {
                        line.version.isEmpty() -> stringResource(R.string.not_installed)
                        line.latest.isEmpty() -> line.version
                        else -> "${line.version} → ${line.latest}"
                    }
                    RowItem(line.name, lead = { Ico(toolIcon(Tool.Program(line.id)), p.fg, size = 20.dp) }) { Tail(version) }
                    if (line.login.isNotEmpty()) {
                        val yes = line.login == "yes"
                        ValueRow(
                            stringResource(R.string.sign_in_state),
                            stringResource(if (yes) R.string.signed_in else R.string.not_signed_in),
                            sub = line.who.ifEmpty { null },
                            valueColor = if (yes) p.mute else p.wait,
                        )
                    }
                    if (line.provider.isNotEmpty()) {
                        ValueRow(
                            stringResource(R.string.provider),
                            line.provider,
                            onClick = if (line.choice != null) ({ picking = line }) else null,
                        )
                        // 各组由谁提供：只看
                        line.groups.forEach { group ->
                            val marked = line.id == point && group.group == "screen"
                            val view = remember { BringIntoViewRequester() }
                            if (marked) LaunchedEffect(Unit) { view.bringIntoView() }
                            Row(
                                Modifier
                                    .fillMaxWidth()
                                    .bringIntoViewRequester(view)
                                    .background(if (marked) p.f1 else Color.Transparent)
                                    .padding(horizontal = EDGE, vertical = 4.dp),
                                horizontalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                Text(group.label, color = p.mute, fontSize = 14.sp)
                                Text(
                                    group.by.ifEmpty { group.missing },
                                    color = if (group.by.isEmpty()) p.wait else p.mute,
                                    fontSize = 14.sp,
                                    textAlign = TextAlign.End,
                                    modifier = Modifier.weight(1f),
                                )
                            }
                        }
                        if (line.groups.isNotEmpty()) Spacer(Modifier.height(8.dp))
                    }
                }
                Spacer(Modifier.navigationBarsPadding().height(24.dp))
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
@Composable
fun PluginsScreen(core: Core, host: String, name: String? = null, open: String? = null, library: Boolean = false, onBack: () -> Unit) {
    val p = kuai
    val scope = rememberCoroutineScope()
    val store = remember(host) { core.pluginStore(host) }
    DisposableEffect(store) { onDispose { store.close() } }
    val feed = remember(host) { StoreFeed() }
    val turn by feed.turn.collectAsState()
    val list = remember(turn) { store.installed() }
    val acts = remember(store) { PluginActs(store, scope) }
    val app = LocalContext.current.applicationContext as Kuai
    val hosts by app.board.hosts.collectAsState()
    val live = hosts?.firstOrNull { it.id == host }?.status is HostStatus.Connected
    // 在下面几处 return 之前：从介绍、设置、「前往启用」回来还在原处
    val scroll = rememberScrollState()
    val found = rememberLazyListState()
    var browsing by rememberSaveable { mutableStateOf(library || open != null) }
    var query by rememberSaveable { mutableStateOf("") }
    var tag by rememberSaveable { mutableStateOf("") }
    var source by rememberSaveable { mutableStateOf("") }
    var sources by rememberSaveable { mutableStateOf(false) }
    val sourceActs = remember(store) { SourceActs(store, scope) }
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
    LaunchedEffect(store, live) {
        store.watch(feed)
        if (live) call { store.refresh() }.onFailure { acts.error = it.reason() }
    }
    LaunchedEffect(store, live, browsing, intro) { if (live && (library || intro != null)) call { store.read(false) } }

    val shown = intro
    if (sources) {
        SourcesScreen(sourceActs, turn, hosts?.firstOrNull { it.id == host }?.name.orEmpty(), live, { read(true) }) { sources = false }
    } else if (shown != null) {
        IntroScreen(store, turn, shown, introFrom, live, acts, onMore = { more = it }) {
            acts.error = null
            if (open != null) onBack() else intro = null
        }
    } else {
        BackHandler(onBack = onBack)
        Column(Modifier.fillMaxSize().background(p.bg).statusBarsPadding()) {
            TopBar(stringResource(R.string.plugins) + name?.let { " · $it" }.orEmpty(), onBack) {
                if (browsing) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        val reading = remember(turn) { store.reading() }
                        if (reading) Sticks(20.dp)
                        BarButton(R.drawable.ic_ellipsis, stringResource(R.string.more)) { menu = true }
                    }
                }
            }
            LibraryTabs(browsing) {
                browsing = it
                acts.error = null
            }
            Box(Modifier.weight(1f)) {
                if (browsing) {
                    StoreList(
                        store,
                        turn,
                        list,
                        live,
                        found,
                        query,
                        tag,
                        source,
                        onQuery = { query = it },
                        onTag = { tag = it },
                        onSource = { source = it },
                        onRead = { read(true) },
                        onSources = { sources = true },
                        onInstall = { acts.adding = true },
                    ) {
                        introFrom = it.source
                        intro = it.name
                    }
                } else {
                    val show = { name: String ->
                        introFrom = ""
                        intro = name
                    }
                    Installed(list, live, acts, scroll, onOpen = show, onMore = { more = it })
                }
            }
        }
    }
    if (menu) {
        Sheet({ menu = false }) {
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
            PluginMenu(line, onDone = { more = null }, acts) { logging = line.name }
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
    acts.removing?.let { (line, closes) ->
        val ask = line.remove ?: return@let
        RemoveSheet(ask, closes, onDismiss = { acts.removing = null }) { data ->
            acts.removing = null
            acts.run { store.remove(line.name, data) }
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

/** 「已安装｜插件库」。 */
@Composable
private fun LibraryTabs(library: Boolean, onPick: (Boolean) -> Unit) {
    Segments(
        listOf(stringResource(R.string.plugins_installed), stringResource(R.string.plugin_library)),
        if (library) 1 else 0,
        Modifier.wide().fillMaxWidth().padding(start = 20.dp, end = 20.dp, top = 8.dp, bottom = 8.dp),
    ) { onPick(it == 1) }
}

@Composable
private fun Installed(list: PluginList?, live: Boolean, acts: PluginActs, scroll: ScrollState, onOpen: (String) -> Unit, onMore: (PluginLine) -> Unit) {
    val p = kuai
    val busy = acts.busy
    Column(Modifier.fillMaxSize().verticalScroll(scroll)) {
        Column(Modifier.wide()) {
            if (list == null && acts.error == null) {
                Lead(stringResource(if (live) R.string.reading else R.string.host_not_connected))
            }
            ErrorLine(acts.error)
            list?.plugins?.forEach { line ->
                InstalledLine(line, live && !busy, onOpen = { onOpen(line.name) }) { onMore(line) }
            }
            if (list != null) {
                Spacer(Modifier.height(18.dp))
                RowItem(stringResource(R.string.plugin_install), icon = R.drawable.ic_plus, enabled = live && !busy, onClick = { acts.adding = true })
                RowItem(
                    stringResource(R.string.check_updates),
                    icon = R.drawable.ic_refresh_cw,
                    enabled = live && !busy,
                    onClick = { acts.run { acts.store.outdated() } },
                ) { if (busy) Sticks(20.dp) }
            }
            Spacer(Modifier.navigationBarsPadding().height(24.dp))
        }
    }
}

/** 一个装着的插件：名称，下面是版本、来自哪里、出了什么问题；右边是状态、新版本。点开看介绍（内置的没有，打开菜单），按住是菜单。 */
@Composable
private fun InstalledLine(line: PluginLine, on: Boolean, onOpen: () -> Unit, onMore: () -> Unit) {
    val p = kuai
    val about = listOf(line.version, line.program, line.groups, line.resident).filter { it.isNotEmpty() }.joinToString(" · ")
    val note = line.failed.ifEmpty { line.note }
    Row(
        Modifier.fillMaxWidth().rowTap(on || line.intro, onLong = onMore, onClick = if (line.intro) onOpen else onMore)
            .heightIn(min = 62.dp).padding(start = EDGE, end = 15.dp, top = 8.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(9.dp),
    ) {
        Column(Modifier.weight(1f)) {
            Text(line.name, color = p.fg, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (about.isNotEmpty()) Text(about, color = p.mute, fontSize = 13.5.sp, lineHeight = 19.sp, maxLines = 2, overflow = TextOverflow.Ellipsis)
            if (line.source.isNotEmpty()) {
                Text(line.source, color = p.dim, fontSize = 13.sp, lineHeight = 19.sp, fontFamily = FontFamily.Monospace, maxLines = 1, overflow = TextOverflow.MiddleEllipsis)
            }
            if (note.isNotEmpty()) {
                val bad = line.failed.isNotEmpty() || line.tone == "bad"
                Text(note, color = if (bad) p.bad else p.mute, fontSize = 13.5.sp, lineHeight = 19.sp)
            }
        }
        Row(Modifier.atMost(0.5f), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(9.dp)) {
            if (line.working.isNotEmpty()) {
                Tail(line.working)
                Sticks(20.dp)
            } else {
                Tail(line.newer.ifEmpty { line.state }, if (line.newer.isNotEmpty()) p.fg else toneColor(line.tone))
            }
        }
        RoundButton(R.drawable.ic_ellipsis, stringResource(R.string.more), kind = Round.BARE, size = 36.dp, iconSize = 18.dp, enabled = on && line.working.isEmpty(), onClick = onMore)
    }
}

/** 一个插件的「⋯」、按住它时的菜单：做得了的都在这。 */
@Composable
private fun PluginMenu(line: PluginLine, onDone: () -> Unit, acts: PluginActs, onLog: () -> Unit) {
    val pick = { run: () -> Unit ->
        onDone()
        run()
    }
    line.enable?.let { ask -> MenuRow(R.drawable.ic_play, ask.label) { pick { acts.turnOn(line) } } }
    if (line.update) MenuRow(R.drawable.ic_circle_arrow_up, stringResource(R.string.update_now), trail = line.newer) { pick { acts.update(line.name) } }
    if (line.settings != null) MenuRow(R.drawable.ic_settings, stringResource(R.string.settings)) { pick { acts.setting = line } }
    if (line.disable) MenuRow(R.drawable.ic_power, stringResource(R.string.disable)) { pick { acts.disable(line.name) } }
    MenuRow(R.drawable.ic_file_text, stringResource(R.string.view_log)) { pick(onLog) }
    if (line.copy) MenuRow(R.drawable.ic_copy, stringResource(R.string.copy_to)) { pick { acts.copying = line } }
    if (line.remove != null) {
        MenuSep()
        MenuRow(R.drawable.ic_trash, stringResource(R.string.uninstall), danger = true) { pick { acts.remove(line) } }
    }
}

/** 插件的设置：清单里声明的几样，一栏一行；存下后插件下次用到时照新的起。 */
@Composable
internal fun PluginSettingsScreen(core: Core, host: String, name: String, ask: PluginSettings, onBack: () -> Unit, onSaved: (PluginList) -> Unit) {
    BackHandler(onBack = onBack)
    val p = kuai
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
    Column(
        Modifier
            .fillMaxSize()
            .background(p.bg)
            .statusBarsPadding()
            .windowInsetsPadding(WindowInsets.navigationBars.union(WindowInsets.ime)),
    ) {
        TopBar(ask.title, onBack, close = true)
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState()).wide().padding(horizontal = EDGE)) {
            PluginForm(ask.cells, typed, side = side) {
                typed = it
                error = null
            }
            Spacer(Modifier.height(16.dp))
        }
        // 在按钮上面：键盘开着也看得见
        ErrorLine(error)
        if (closes.isNotEmpty()) {
            Text(closes, color = p.mute, fontSize = 14.sp, lineHeight = 20.sp, modifier = Modifier.wide().padding(start = EDGE, end = EDGE, top = 6.dp))
        }
        Column(Modifier.wide().padding(start = 20.dp, end = 20.dp, top = 12.dp, bottom = 16.dp)) {
            Btn(stringResource(R.string.save), kind = Kind.MAIN, wide = true, busy = busy) {
                busy = true
                scope.launch {
                    call { core.pluginConfigure(host, name, typed) }.fold(onSaved) { error = it.reason() }
                    busy = false
                }
            }
        }
    }
}

/** 会话的「⋯」里：这一次运行各组由谁提供（同电脑版详情面板的「提供方」）；没有插件在做的不出。 */
@Composable
internal fun ProviderLines(core: Core, host: String, id: String) {
    val p = kuai
    var rows by remember { mutableStateOf<List<SessionProvider>>(emptyList()) }
    LaunchedEffect(id) { rows = call { core.sessionProviders(host, id) }.getOrDefault(emptyList()) }
    if (rows.isEmpty()) return
    MenuSep()
    SectionLabel(stringResource(R.string.provider), first = true)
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
    Spacer(Modifier.height(8.dp))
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

/** 卸载前的确认：会断开、关闭哪些（`closes`），删什么；它存过数据的多一个开关（默认不删）。 */
@Composable
private fun RemoveSheet(ask: RemoveAsk, closes: String, onDismiss: () -> Unit, onRemove: (Boolean) -> Unit) {
    var data by remember { mutableStateOf(false) }
    Sheet(onDismiss, ask.title, scroll = true) {
        SheetText(listOf(closes, ask.body).filter { it.isNotEmpty() }.joinToString("\n"))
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
        SearchField(source, stringResource(R.string.plugin_source_hint), icon = R.drawable.ic_folder_git_2) { source = it }
        Lead(stringResource(R.string.plugin_install_note))
        Btns {
            Btn(stringResource(R.string.cancel), Modifier.weight(1f), onClick = onDismiss)
            Btn(stringResource(R.string.update_install), Modifier.weight(1f), Kind.MAIN, enabled = source.isNotBlank()) { onInstall(source.trim()) }
        }
    }
}
