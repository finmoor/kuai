package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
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
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CheckboxDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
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
                    Text(
                        stringResource(R.string.checking),
                        color = p.mute,
                        fontSize = 14.sp,
                        modifier = Modifier.padding(horizontal = 20.dp, vertical = 12.dp),
                    )
                }
                ErrorLine(error)
                ErrorLine(failed)
                lines?.forEach { line ->
                    Spacer(Modifier.height(12.dp))
                    Group {
                        Row(
                            Modifier.fillMaxWidth().heightIn(min = 54.dp).padding(start = 16.dp, end = 12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            Ico(toolIcon(Tool.Program(line.id)), p.fg, size = 20.dp)
                            Text(
                                line.name,
                                color = p.fg,
                                fontSize = 16.sp,
                                fontWeight = FontWeight.SemiBold,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f),
                            )
                            val version = when {
                                line.version.isEmpty() -> stringResource(R.string.not_installed)
                                line.latest.isEmpty() -> line.version
                                else -> "${line.version} → ${line.latest}"
                            }
                            Text(version, color = p.mute, fontSize = 13.5.sp, fontFamily = if (line.version.isEmpty()) null else FontFamily.Monospace)
                        }
                        if (line.login.isNotEmpty()) {
                            RowLine()
                            val yes = line.login == "yes"
                            ValueRow(
                                stringResource(R.string.sign_in_state),
                                stringResource(if (yes) R.string.signed_in else R.string.not_signed_in),
                                sub = line.who.ifEmpty { null },
                                valueColor = if (yes) p.green else p.waitText,
                            )
                        }
                        if (line.provider.isNotEmpty()) {
                            RowLine()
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
                                        .background(if (marked) p.accText.copy(alpha = 0.12f) else Color.Transparent)
                                        .padding(start = 16.dp, end = 12.dp, top = 4.dp, bottom = 4.dp),
                                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                                ) {
                                    Text(group.label, color = p.mute, fontSize = 13.sp)
                                    Text(
                                        group.by.ifEmpty { group.missing },
                                        color = if (group.by.isEmpty()) p.waitText else p.mute,
                                        fontSize = 13.sp,
                                        textAlign = TextAlign.End,
                                        modifier = Modifier.weight(1f),
                                    )
                                }
                            }
                            if (line.groups.isNotEmpty()) Spacer(Modifier.height(8.dp))
                        }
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
 * `name`：从另一台复制过来的，标题写上是哪台。[open]：直接打开插件库里的这一个，看完就返回。
 */
@Composable
fun PluginsScreen(core: Core, host: String, name: String? = null, open: String? = null, onBack: () -> Unit) {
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
    var library by rememberSaveable { mutableStateOf(open != null) }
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
    LaunchedEffect(store, live, library, intro) { if (live && (library || intro != null)) call { store.read(false) } }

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
            TitleBar(stringResource(R.string.plugins) + name?.let { " · $it" }.orEmpty(), null, onBack) {
                if (library) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        val reading = remember(turn) { store.reading() }
                        if (reading) Spinner(18.dp)
                        BarButton(R.drawable.ic_ellipsis_vertical, stringResource(R.string.more)) { menu = true }
                    }
                }
            }
            LibraryTabs(library) {
                library = it
                acts.error = null
            }
            Box(Modifier.weight(1f)) {
                if (library) {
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
        Sheet({ more = null }) {
            Text(line.name, color = p.fg, fontSize = 17.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(horizontal = 18.dp, vertical = 10.dp))
            PluginMenu(line, onDone = { more = null }, acts, inside = intro != null) { logging = line.name }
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
        RemoveDialog(ask, closes, onDismiss = { acts.removing = null }) { data ->
            acts.removing = null
            acts.run { store.remove(line.name, data) }
        }
    }
    acts.copying?.let { line ->
        CopyDialog(core, host, line.name, onDismiss = { acts.copying = null }) { to ->
            acts.copying = null
            there = to
        }
    }
    if (acts.adding) {
        InstallDialog(onDismiss = { acts.adding = false }) { source ->
            acts.adding = false
            // 装上的在「已安装」里等着确认
            library = false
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
        Modifier.wide().padding(start = 16.dp, end = 16.dp, top = 2.dp, bottom = 10.dp),
    ) { onPick(it == 1) }
}

/** 几段里选一段；选中的那块同首页的几个标签。 */
@Composable
internal fun Segments(labels: List<String>, at: Int, modifier: Modifier = Modifier, onPick: (Int) -> Unit) {
    val p = kuai
    Row(
        modifier.clip(RoundedCornerShape(13.dp)).background(p.track).padding(3.dp),
        horizontalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        labels.forEachIndexed { i, label ->
            val on = i == at
            val shape = RoundedCornerShape(10.dp)
            Box(
                Modifier
                    .weight(1f)
                    .heightIn(min = 36.dp)
                    .then(if (on) Modifier.shadow(2.dp, shape) else Modifier)
                    .clip(shape)
                    .background(if (on) p.raised else Color.Transparent)
                    .selectable(selected = on, role = Role.Tab) { onPick(i) },
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    label,
                    color = if (on) p.fg else p.mute,
                    fontSize = 14.5.sp,
                    fontWeight = if (on) FontWeight.SemiBold else FontWeight.Medium,
                    maxLines = 1,
                )
            }
        }
    }
}

@Composable
private fun Installed(list: PluginList?, live: Boolean, acts: PluginActs, scroll: ScrollState, onOpen: (String) -> Unit, onMore: (PluginLine) -> Unit) {
    val p = kuai
    val busy = acts.busy
    Column(Modifier.fillMaxSize().verticalScroll(scroll)) {
        Column(Modifier.wide()) {
            if (list == null && acts.error == null) {
                Text(
                    stringResource(if (live) R.string.reading else R.string.host_not_connected),
                    color = p.mute,
                    fontSize = 14.sp,
                    modifier = Modifier.padding(horizontal = 20.dp, vertical = 12.dp),
                )
            }
            ErrorLine(acts.error)
            list?.plugins?.forEach { line ->
                Spacer(Modifier.height(12.dp))
                Group { PluginCard(line, live && !busy, acts, onOpen = { onOpen(line.name) }) { onMore(line) } }
            }
            if (list != null) {
                Spacer(Modifier.height(12.dp))
                Group {
                    Row(
                        Modifier.fillMaxWidth().heightIn(min = 54.dp).clickable(enabled = live && !busy) { acts.adding = true }.padding(horizontal = 16.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(stringResource(R.string.plugin_install), color = p.accText, fontSize = 16.sp)
                    }
                    RowLine()
                    Row(
                        Modifier.fillMaxWidth().heightIn(min = 54.dp).clickable(enabled = live && !busy) { acts.run { acts.store.outdated() } }.padding(horizontal = 16.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(stringResource(R.string.check_updates), color = p.accText, fontSize = 16.sp, modifier = Modifier.weight(1f))
                        if (busy) Spinner(16.dp)
                    }
                }
            }
            Spacer(Modifier.navigationBarsPadding().height(24.dp))
        }
    }
}

/** 一个插件：名称和状态，版本、程序、提供的组，来源；另装的点开看介绍，下面一排是常用的，少用的收在「更多」里。 */
@Composable
private fun PluginCard(line: PluginLine, on: Boolean, acts: PluginActs, onOpen: () -> Unit, onMore: () -> Unit) {
    // 内置的多半没有能点的：「更多」放在旁边，不另占一排
    val bare = line.builtin && line.settings == null && !line.disable && line.enable == null
    Row(verticalAlignment = Alignment.CenterVertically) {
        CardText(line, Modifier.weight(1f).then(if (line.intro) Modifier.clickable(onClick = onOpen) else Modifier))
        if (bare) MoreDots(on, onMore)
    }
    if (bare) return
    RowLine()
    val p = kuai
    if (line.working.isNotEmpty()) {
        Row(
            Modifier.fillMaxWidth().heightIn(min = 48.dp).padding(horizontal = 16.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
        ) {
            Spinner(15.dp)
            Text(line.working, color = p.mute, fontSize = 14.sp)
        }
        return
    }
    FlowRow(Modifier.fillMaxWidth().padding(horizontal = 6.dp), horizontalArrangement = Arrangement.End, verticalArrangement = Arrangement.Center) {
        line.enable?.let { ask ->
            TextButton(onClick = { acts.turnOn(line) }, enabled = on) {
                Text(ask.label, color = p.accText, fontWeight = if (ask.primary) FontWeight.SemiBold else null)
            }
        }
        if (line.settings != null) {
            TextButton(onClick = { acts.setting = line }, enabled = on) { Text(stringResource(R.string.settings), color = p.fg) }
        }
        if (line.disable) {
            TextButton(onClick = { acts.disable(line.name) }, enabled = on) { Text(stringResource(R.string.disable), color = p.fg) }
        }
        if (line.update) {
            val fresh = line.newer.isNotEmpty()
            TextButton(onClick = { acts.update(line.name) }, enabled = on) {
                Text(
                    stringResource(R.string.update_now),
                    color = if (fresh) p.accText else p.fg,
                    fontWeight = if (fresh) FontWeight.SemiBold else null,
                )
            }
        }
        MoreDots(on, onMore)
    }
}

@Composable
private fun MoreDots(on: Boolean, onClick: () -> Unit) {
    val label = stringResource(R.string.more)
    Box(
        Modifier.size(48.dp).clip(CircleShape).clickable(enabled = on, onClick = onClick).semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) { Ico(R.drawable.ic_ellipsis_vertical, kuai.mute, size = 19.dp) }
}

@Composable
private fun CardText(line: PluginLine, modifier: Modifier) {
    val p = kuai
    Column(modifier.padding(horizontal = 16.dp, vertical = 12.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Text(
                line.name,
                color = p.fg,
                fontSize = 16.sp,
                fontWeight = FontWeight.SemiBold,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            if (line.newer.isNotEmpty()) {
                Text(
                    line.newer,
                    color = p.accText,
                    fontSize = 12.sp,
                    modifier = Modifier.clip(RoundedCornerShape(9.dp)).background(p.accText.copy(alpha = 0.14f)).padding(horizontal = 7.dp, vertical = 1.dp),
                )
            }
            Text(line.state, color = toneColor(line.tone), fontSize = 13.sp, textAlign = TextAlign.End)
        }
        val about = listOf(line.version, line.program, line.groups, line.resident).filter { it.isNotEmpty() }.joinToString(" · ")
        if (about.isNotEmpty()) {
            Text(about, color = p.mute, fontSize = 13.5.sp, lineHeight = 20.sp, modifier = Modifier.padding(top = 3.dp))
        }
        if (line.source.isNotEmpty()) {
            Text(
                line.source,
                color = p.mute,
                fontSize = 12.5.sp,
                fontFamily = FontFamily.Monospace,
                maxLines = 1,
                overflow = TextOverflow.MiddleEllipsis,
                modifier = Modifier.padding(top = 2.dp),
            )
        }
        if (line.note.isNotEmpty()) {
            Text(line.note, color = if (line.tone == "bad") p.red else p.mute, fontSize = 12.5.sp, lineHeight = 18.sp, modifier = Modifier.padding(top = 2.dp))
        }
        if (line.failed.isNotEmpty()) {
            Text(line.failed, color = p.red, fontSize = 12.5.sp, lineHeight = 18.sp, modifier = Modifier.padding(top = 2.dp))
        }
    }
}

/** 一个插件的「更多」。`inside`：在介绍里，那里没有一排按钮，都放这。 */
@Composable
private fun PluginMenu(line: PluginLine, onDone: () -> Unit, acts: PluginActs, inside: Boolean, onLog: () -> Unit) {
    val pick = { run: () -> Unit ->
        onDone()
        run()
    }
    if (inside && line.disable) MenuRow(R.drawable.ic_power, stringResource(R.string.disable)) { pick { acts.disable(line.name) } }
    if (inside && line.update) MenuRow(R.drawable.ic_circle_arrow_up, stringResource(R.string.update_now)) { pick { acts.update(line.name) } }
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
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState()).wide().padding(horizontal = 16.dp)) {
            PluginForm(ask.cells, typed, side = side) {
                typed = it
                error = null
            }
            Spacer(Modifier.height(16.dp))
        }
        // 在按钮上面：键盘开着也看得见
        ErrorLine(error)
        if (closes.isNotEmpty()) {
            Text(closes, color = p.mute, fontSize = 13.sp, lineHeight = 19.sp, modifier = Modifier.wide().padding(start = 18.dp, end = 18.dp, top = 6.dp))
        }
        Column(Modifier.padding(16.dp)) {
            WideButton(stringResource(R.string.save), enabled = true, busy = busy) {
                if (busy) return@WideButton
                busy = true
                scope.launch {
                    call { core.pluginConfigure(host, name, typed) }.fold(onSaved) { error = it.reason() }
                    busy = false
                }
            }
        }
    }
}

/** 「复制到…」（同电脑版）：选其他主机。复制过去是未确认的，每台那一行给「前往启用」（`onEnable`）。 */
@Composable
private fun CopyDialog(core: Core, host: String, name: String, onDismiss: () -> Unit, onEnable: (CopyHost) -> Unit) {
    val p = kuai
    val scope = rememberCoroutineScope()
    var hosts by remember { mutableStateOf<List<CopyHost>?>(null) }
    val picked = remember { mutableStateMapOf<String, Boolean>() }
    // 各台的结果：正在复制是 null，成了是空的，没成是原因
    val done = remember { mutableStateMapOf<String, String?>() }
    LaunchedEffect(Unit) { hosts = call { core.pluginCopyHosts(host, name) }.getOrDefault(emptyList()) }
    val started = done.isNotEmpty()
    val chosen = hosts.orEmpty().filter { it.can && picked[it.host] == true }
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = p.raised,
        title = { Text(stringResource(R.string.copy_plugin_title, name), color = p.fg, fontSize = 18.sp) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                if (hosts == null) Text(stringResource(R.string.checking), color = p.mute, fontSize = 14.sp)
                hosts?.forEach { one ->
                    val usable = one.can && !started
                    val tried = one.host in done
                    val failed = done[one.host].orEmpty()
                    Row(
                        Modifier
                            .fillMaxWidth()
                            .offset(x = (-14).dp)
                            .clip(RoundedCornerShape(8.dp))
                            .clickable(enabled = usable) { picked[one.host] = picked[one.host] != true },
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Checkbox(
                            checked = picked[one.host] == true,
                            onCheckedChange = { picked[one.host] = it },
                            enabled = usable,
                            colors = CheckboxDefaults.colors(checkedColor = p.accText, uncheckedColor = p.mute, checkmarkColor = p.raised),
                        )
                        Column(Modifier.weight(1f)) {
                            Text(one.name, color = if (one.can) p.fg else p.mute, fontSize = 15.sp)
                            val (note, color) = when {
                                !tried -> one.note to p.mute
                                done[one.host] == null -> stringResource(R.string.copying) to p.mute
                                failed.isEmpty() -> stringResource(R.string.copied_plugin) to p.green
                                else -> failed to p.red
                            }
                            if (note.isNotEmpty()) Text(note, color = color, fontSize = 13.sp, lineHeight = 18.sp)
                        }
                        if (tried && done[one.host] != null && failed.isEmpty()) {
                            TextButton(onClick = { onEnable(one) }) { Text(stringResource(R.string.go_enable), color = p.accText) }
                        }
                    }
                }
                Text(
                    stringResource(R.string.copy_plugin_note),
                    color = p.mute,
                    fontSize = 13.sp,
                    lineHeight = 19.sp,
                    modifier = Modifier.padding(top = 8.dp),
                )
            }
        },
        confirmButton = {
            if (started) {
                TextButton(onClick = onDismiss) { Text(stringResource(R.string.done), color = p.accText) }
            } else {
                TextButton(
                    onClick = {
                        chosen.forEach { one ->
                            done[one.host] = null
                            scope.launch {
                                call { core.pluginCopy(host, name, one.host) }.fold({ done[one.host] = "" }, { done[one.host] = it.reason() })
                            }
                        }
                    },
                    enabled = chosen.isNotEmpty(),
                ) { Text(stringResource(R.string.copy), color = if (chosen.isNotEmpty()) p.accText else p.mute) }
            }
        },
        dismissButton = if (started) null else ({ TextButton(onClick = onDismiss) { Text(stringResource(R.string.cancel), color = p.fg) } }),
    )
}

/** 会话的「⋯」里：这一次运行各组由谁提供（同电脑版详情面板的「提供方」）；没有插件在做的不出。 */
@Composable
internal fun ProviderLines(core: Core, host: String, id: String) {
    val p = kuai
    var rows by remember { mutableStateOf<List<SessionProvider>>(emptyList()) }
    LaunchedEffect(id) { rows = call { core.sessionProviders(host, id) }.getOrDefault(emptyList()) }
    if (rows.isEmpty()) return
    MenuSep()
    Text(stringResource(R.string.provider), color = p.mute, fontSize = 13.sp, modifier = Modifier.padding(start = 18.dp, top = 10.dp, bottom = 4.dp))
    rows.forEach { row ->
        Row(Modifier.fillMaxWidth().padding(horizontal = 18.dp, vertical = 5.dp), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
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

/** 卸载前的确认：会断开、关闭哪些（`closes`），删什么；它存过数据的多一个勾选项（默认不删）。 */
@Composable
private fun RemoveDialog(ask: RemoveAsk, closes: String, onDismiss: () -> Unit, onRemove: (Boolean) -> Unit) {
    val p = kuai
    var data by remember { mutableStateOf(false) }
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = p.raised,
        title = { Text(ask.title, color = p.fg, fontSize = 18.sp) },
        text = {
            Column {
                Text(listOf(closes, ask.body).filter { it.isNotEmpty() }.joinToString("\n"), color = p.mute, fontSize = 15.sp)
                if (ask.data.isNotEmpty()) {
                    // 勾选框自带 48dp 的点按区：往左挪，方框和上面的字对齐
                    Row(
                        Modifier.fillMaxWidth().padding(top = 8.dp).offset(x = (-14).dp).clip(RoundedCornerShape(8.dp)).clickable { data = !data },
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Checkbox(
                            checked = data,
                            onCheckedChange = { data = it },
                            colors = CheckboxDefaults.colors(checkedColor = p.accText, uncheckedColor = p.mute, checkmarkColor = p.raised),
                        )
                        Text(ask.data, color = p.fg, fontSize = 15.sp)
                    }
                }
            }
        },
        confirmButton = { TextButton(onClick = { onRemove(data) }) { Text(stringResource(R.string.uninstall), color = p.red) } },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.cancel), color = p.fg) } },
    )
}

/** 「安装插件…」：填主机上的目录或 git 地址。 */
@Composable
private fun InstallDialog(onDismiss: () -> Unit, onInstall: (String) -> Unit) {
    val p = kuai
    var source by remember { mutableStateOf("") }
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = p.raised,
        title = { Text(stringResource(R.string.plugin_install_title), color = p.fg, fontSize = 18.sp) },
        text = {
            Column {
                BasicTextField(
                    value = source,
                    onValueChange = { source = it },
                    singleLine = true,
                    textStyle = TextStyle(color = p.fg, fontSize = 15.sp, fontFamily = FontFamily.Monospace),
                    cursorBrush = SolidColor(p.accText),
                    decorationBox = { field ->
                        if (source.isEmpty()) Text(stringResource(R.string.plugin_source_hint), color = p.mute, fontSize = 15.sp, maxLines = 1)
                        field()
                    },
                    modifier = Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(12.dp))
                        .background(p.surf)
                        .padding(horizontal = 14.dp, vertical = 13.dp),
                )
                Text(
                    stringResource(R.string.plugin_install_note),
                    color = p.mute,
                    fontSize = 13.sp,
                    lineHeight = 19.sp,
                    modifier = Modifier.padding(top = 8.dp),
                )
            }
        },
        confirmButton = {
            TextButton(onClick = { onInstall(source.trim()) }, enabled = source.isNotBlank()) {
                Text(stringResource(R.string.update_install), color = if (source.isNotBlank()) p.accText else p.mute)
            }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.cancel), color = p.fg) } },
    )
}
