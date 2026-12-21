package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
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
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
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
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.PluginLine
import io.github.finmoor.kuai.core.PluginList
import io.github.finmoor.kuai.core.ProgramLine
import io.github.finmoor.kuai.core.RemoveAsk
import io.github.finmoor.kuai.front.Tool
import kotlinx.coroutines.launch

/**
 * 主机页 →「AI 程序」（同电脑版「管理此主机」的那一页）：各家程序的版本、登录状态和提供方。有第二个候选时
 * 点「提供方」改整家由谁提供；各组由谁提供只看，在电脑版、网页里改。
 */
@Composable
fun ProgramsScreen(core: Core, host: String, onBack: () -> Unit) {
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
                                Row(
                                    Modifier.fillMaxWidth().padding(start = 16.dp, end = 12.dp, bottom = 8.dp),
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
 */
@Composable
fun PluginsScreen(core: Core, host: String, onBack: () -> Unit) {
    BackHandler(onBack = onBack)
    val p = kuai
    val scope = rememberCoroutineScope()
    var list by remember { mutableStateOf<PluginList?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    var enabling by remember { mutableStateOf<PluginLine?>(null) }
    var removing by remember { mutableStateOf<PluginLine?>(null) }
    var adding by remember { mutableStateOf(false) }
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
    Column(Modifier.fillMaxSize().background(p.bg).statusBarsPadding()) {
        TopBar(stringResource(R.string.plugins), onBack)
        Column(Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState())) {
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
            Text(line.state, color = tone, fontSize = 13.sp, textAlign = TextAlign.End)
        }
        val about = listOf(line.version, line.program, line.groups).filter { it.isNotEmpty() }.joinToString(" · ")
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
            Text(line.note, color = p.red, fontSize = 12.5.sp, lineHeight = 18.sp, modifier = Modifier.padding(top = 2.dp))
        }
    }
    if (line.builtin) return
    RowLine()
    Row(Modifier.fillMaxWidth().padding(horizontal = 6.dp), horizontalArrangement = Arrangement.End) {
        line.enable?.let { ask ->
            TextButton(onClick = onEnable, enabled = !busy) {
                Text(ask.label, color = p.accText, fontWeight = if (ask.primary) FontWeight.SemiBold else null)
            }
        }
        if (line.disable) {
            TextButton(onClick = { onDo("disable") }, enabled = !busy) { Text(stringResource(R.string.disable), color = p.fg) }
        }
        if (line.update) {
            TextButton(onClick = { onDo("update") }, enabled = !busy) { Text(stringResource(R.string.update_now), color = p.fg) }
        }
        if (line.remove != null) {
            TextButton(onClick = onRemove, enabled = !busy) { Text(stringResource(R.string.uninstall), color = p.red) }
        }
    }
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
