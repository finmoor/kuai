package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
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
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CheckboxDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.CopyHost
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.FieldFrom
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
                    scope.launch {
                        call { core.pickProvider(host, line.id, option.value) }.onFailure { error = it.reason() }
                        load(false)
                    }
                }
            }
        }
    }
}

/**
 * 主机页 →「插件」（同电脑版「管理此主机」的那一页）：此主机上的插件，安装、启用（先确认）、停用、更新、卸载。
 * `name`：从另一台复制过来的，标题写上是哪台。
 */
@Composable
fun PluginsScreen(core: Core, host: String, name: String? = null, onBack: () -> Unit) {
    BackHandler(onBack = onBack)
    val p = kuai
    val scope = rememberCoroutineScope()
    // 在下面几处 return 之前：从「设置」「前往启用」回来还在原处
    val scroll = rememberScrollState()
    var list by remember { mutableStateOf<PluginList?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    var enabling by remember { mutableStateOf<PluginLine?>(null) }
    var removing by remember { mutableStateOf<PluginLine?>(null) }
    var adding by remember { mutableStateOf(false) }
    var copying by remember { mutableStateOf<PluginLine?>(null) }
    var setting by remember { mutableStateOf<PluginLine?>(null) }
    // 「前往启用」：复制到的那台的插件页
    var there by remember { mutableStateOf<CopyHost?>(null) }
    // 让主机做一个改动（回的是改完以后的整份）；出错写原因，再读一遍
    fun run(block: () -> PluginList) {
        if (busy) return
        busy = true
        error = null
        scope.launch {
            call(block).fold({ list = it }) {
                error = it.reason()
                call { core.plugins(host) }.onSuccess { fresh -> list = fresh }
            }
            busy = false
        }
    }
    LaunchedEffect(host) { call { core.plugins(host) }.fold({ list = it }, { error = it.reason() }) }
    setting?.let { line ->
        val ask = line.settings ?: return@let
        return PluginSettingsScreen(core, host, line.name, ask, onBack = { setting = null }) {
            list = it
            setting = null
        }
    }
    there?.let { to -> return PluginsScreen(core, to.host, to.name) { there = null } }
    Column(Modifier.fillMaxSize().background(p.bg).statusBarsPadding()) {
        TopBar(stringResource(R.string.plugins) + name?.let { " · $it" }.orEmpty(), onBack)
        Column(Modifier.weight(1f).fillMaxWidth().verticalScroll(scroll)) {
            Column(Modifier.wide()) {
                Text(
                    stringResource(R.string.plugins_sub),
                    color = p.mute,
                    fontSize = 13.5.sp,
                    lineHeight = 20.sp,
                    modifier = Modifier.padding(start = 20.dp, end = 20.dp, top = 4.dp),
                )
                if (list == null && error == null) {
                    Text(
                        stringResource(R.string.reading),
                        color = p.mute,
                        fontSize = 14.sp,
                        modifier = Modifier.padding(horizontal = 20.dp, vertical = 12.dp),
                    )
                }
                ErrorLine(error)
                list?.plugins?.forEach { line ->
                    Spacer(Modifier.height(12.dp))
                    Group { PluginCard(line, busy, onEnable = { enabling = line }, onRemove = { removing = line }) { what ->
                        when (what) {
                            "disable" -> run { core.pluginDisable(host, line.name) }
                            "update" -> run { core.pluginUpdate(host, line.name) }
                            "copy" -> copying = line
                            "settings" -> setting = line
                        }
                    } }
                }
                if (list != null) {
                    Spacer(Modifier.height(12.dp))
                    Group {
                        Row(
                            Modifier.fillMaxWidth().heightIn(min = 54.dp).clickable(enabled = !busy) { adding = true }.padding(horizontal = 16.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text(stringResource(R.string.plugin_install), color = p.accText, fontSize = 16.sp)
                        }
                        RowLine()
                        Row(
                            Modifier.fillMaxWidth().heightIn(min = 54.dp).clickable(enabled = !busy) { run { core.pluginOutdated(host) } }.padding(horizontal = 16.dp),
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
    enabling?.let { line ->
        val ask = line.enable ?: return@let
        // 启用的是别人的代码：按钮不是红的，但要明确点「启用」
        Confirm(ask.title, ask.body, stringResource(R.string.enable), danger = false, onDismiss = { enabling = null }) {
            enabling = null
            run { core.pluginEnable(host, line.name, ask.digest) }
        }
    }
    removing?.let { line ->
        val ask = line.remove ?: return@let
        RemoveDialog(ask, onDismiss = { removing = null }) { data ->
            removing = null
            run { core.pluginRemove(host, line.name, data) }
        }
    }
    copying?.let { line ->
        CopyDialog(core, host, line.name, onDismiss = { copying = null }) { to ->
            copying = null
            there = to
        }
    }
    if (adding) {
        InstallDialog(onDismiss = { adding = false }) { source ->
            adding = false
            run { core.pluginAdd(host, source) }
        }
    }
}

/** 一个插件：名称和状态，版本、程序、提供的组，来源；另装的下面一排按钮。 */
@Composable
private fun PluginCard(line: PluginLine, busy: Boolean, onEnable: () -> Unit, onRemove: () -> Unit, onDo: (String) -> Unit) {
    val p = kuai
    val tone = when (line.tone) {
        "ok" -> p.green
        "warn" -> p.waitText
        "bad" -> p.red
        else -> p.mute
    }
    Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp)) {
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
            Text(line.state, color = tone, fontSize = 13.sp, textAlign = TextAlign.End)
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
    }
    if (line.builtin && line.settings == null) return
    RowLine()
    FlowRow(Modifier.fillMaxWidth().padding(horizontal = 6.dp), horizontalArrangement = Arrangement.End) {
        line.enable?.let { ask ->
            TextButton(onClick = onEnable, enabled = !busy) {
                Text(ask.label, color = p.accText, fontWeight = if (ask.primary) FontWeight.SemiBold else null)
            }
        }
        if (line.settings != null) {
            TextButton(onClick = { onDo("settings") }, enabled = !busy) { Text(stringResource(R.string.settings), color = p.fg) }
        }
        if (line.disable) {
            TextButton(onClick = { onDo("disable") }, enabled = !busy) { Text(stringResource(R.string.disable), color = p.fg) }
        }
        if (line.update) {
            val fresh = line.newer.isNotEmpty()
            TextButton(onClick = { onDo("update") }, enabled = !busy) {
                Text(
                    stringResource(R.string.update_now),
                    color = if (fresh) p.accText else p.fg,
                    fontWeight = if (fresh) FontWeight.SemiBold else null,
                )
            }
        }
        if (line.copy) {
            TextButton(onClick = { onDo("copy") }, enabled = !busy) { Text(stringResource(R.string.copy_to), color = p.fg) }
        }
        if (line.remove != null) {
            TextButton(onClick = onRemove, enabled = !busy) { Text(stringResource(R.string.uninstall), color = p.red) }
        }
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

/** 卸载前的确认：删什么；它存过数据的多一个勾选项（默认不删）。 */
@Composable
private fun RemoveDialog(ask: RemoveAsk, onDismiss: () -> Unit, onRemove: (Boolean) -> Unit) {
    val p = kuai
    var data by remember { mutableStateOf(false) }
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = p.raised,
        title = { Text(ask.title, color = p.fg, fontSize = 18.sp) },
        text = {
            Column {
                Text(ask.body, color = p.mute, fontSize = 15.sp)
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
