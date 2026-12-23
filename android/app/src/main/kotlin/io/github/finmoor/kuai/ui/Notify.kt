package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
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
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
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
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.FieldFrom
import io.github.finmoor.kuai.core.NotifyDraft
import io.github.finmoor.kuai.core.NotifyFilled
import io.github.finmoor.kuai.core.NotifyLine
import kotlinx.coroutines.launch

/**
 * 主机页 →「通知」（同电脑版「管理此主机」的那一页）：此主机上的事发到哪。各个通知渠道，添加、编辑、停用、删除、
 * 发测试通知；最近一次没发出去的写原因。
 */
@Composable
fun NotifyScreen(core: Core, host: String, onBack: () -> Unit) {
    val p = kuai
    val scope = rememberCoroutineScope()
    var list by remember { mutableStateOf<List<NotifyLine>?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    // 刚往哪个发成了测试通知
    var sent by remember { mutableStateOf<String?>(null) }
    var removing by remember { mutableStateOf<NotifyLine?>(null) }
    var editing by remember { mutableStateOf<NotifyDraft?>(null) }
    // 让主机做一个改动（回的是改完以后的整份）；出错写原因，再读一遍
    fun run(block: () -> List<NotifyLine>) {
        if (busy) return
        busy = true
        error = null
        sent = null
        scope.launch {
            call(block).fold({ list = it }) {
                error = it.reason()
                call { core.notifyList(host) }.onSuccess { fresh -> list = fresh }
            }
            busy = false
        }
    }
    // 没发出去的原因主机记在那一行，再读一遍就有，不另外写
    fun test(id: String) {
        if (busy) return
        busy = true
        error = null
        sent = null
        scope.launch {
            call { core.notifyTest(host, id) }.fold({
                list = it
                sent = id
            }) { call { core.notifyList(host) }.fold({ fresh -> list = fresh }, { err -> error = err.reason() }) }
            busy = false
        }
    }
    fun edit(id: String) {
        if (busy) return
        scope.launch { call { core.notifyDraft(host, id) }.fold({ editing = it; error = null }, { error = it.reason() }) }
    }
    LaunchedEffect(host) { call { core.notifyList(host) }.fold({ list = it }, { error = it.reason() }) }
    editing?.let { draft ->
        NotifyForm(core, host, draft, onBack = { editing = null }) {
            list = it
            sent = null
            editing = null
        }
        return
    }
    BackHandler(onBack = onBack)
    Column(Modifier.fillMaxSize().background(p.bg).statusBarsPadding()) {
        TopBar(stringResource(R.string.notify), onBack)
        Column(Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState())) {
            Column(Modifier.wide()) {
                Text(
                    stringResource(R.string.notify_sub),
                    color = p.mute,
                    fontSize = 13.5.sp,
                    lineHeight = 20.sp,
                    modifier = Modifier.padding(start = 20.dp, end = 20.dp, top = 4.dp),
                )
                val note = when {
                    list == null && error == null -> R.string.reading
                    list?.isEmpty() == true -> R.string.notify_none
                    else -> null
                }
                note?.let {
                    Text(stringResource(it), color = p.mute, fontSize = 14.sp, modifier = Modifier.padding(horizontal = 20.dp, vertical = 12.dp))
                }
                ErrorLine(error)
                list?.forEach { line ->
                    Spacer(Modifier.height(12.dp))
                    Group {
                        NotifyCard(line, busy, sent == line.id) { what ->
                            when (what) {
                                "test" -> test(line.id)
                                "edit" -> edit(line.id)
                                "toggle" -> run { core.notifyToggle(host, line.id) }
                                "remove" -> removing = line
                            }
                        }
                    }
                }
                if (list != null) {
                    Spacer(Modifier.height(12.dp))
                    Group {
                        Row(
                            Modifier.fillMaxWidth().heightIn(min = 54.dp).clickable(enabled = !busy) { edit("") }.padding(horizontal = 16.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text(stringResource(R.string.notify_add), color = p.accText, fontSize = 16.sp)
                        }
                    }
                }
                Spacer(Modifier.navigationBarsPadding().height(24.dp))
            }
        }
    }
    removing?.let { line ->
        Confirm(
            stringResource(R.string.notify_remove_title),
            stringResource(R.string.notify_remove_body, line.name),
            stringResource(R.string.delete),
            onDismiss = { removing = null },
        ) {
            removing = null
            run { core.notifyRemove(host, line.id) }
        }
    }
}

/** 一个渠道：名称和状态，渠道，要哪几类通知，没发出去的原因；下面一排按钮。 */
@Composable
private fun NotifyCard(line: NotifyLine, busy: Boolean, sent: Boolean, onDo: (String) -> Unit) {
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
        Text(line.channel, color = p.mute, fontSize = 13.5.sp, lineHeight = 20.sp, modifier = Modifier.padding(top = 3.dp))
        if (line.kinds.isNotEmpty()) Text(line.kinds, color = p.mute, fontSize = 13.5.sp, lineHeight = 20.sp)
        val note = if (sent) stringResource(R.string.notify_sent) else line.note
        if (note.isNotEmpty()) {
            val color = if (sent) p.green else if (line.tone == "bad") p.red else p.mute
            Text(note, color = color, fontSize = 12.5.sp, lineHeight = 18.sp, modifier = Modifier.padding(top = 2.dp))
        }
    }
    RowLine()
    Row(Modifier.fillMaxWidth().padding(horizontal = 6.dp), horizontalArrangement = Arrangement.End) {
        if (line.usable) {
            TextButton(onClick = { onDo("test") }, enabled = !busy) { Text(stringResource(R.string.notify_test), color = p.fg) }
            TextButton(onClick = { onDo("edit") }, enabled = !busy) { Text(stringResource(R.string.notify_edit), color = p.fg) }
            TextButton(onClick = { onDo("toggle") }, enabled = !busy) {
                Text(stringResource(if (line.enabled) R.string.disable else R.string.enable), color = p.fg)
            }
        }
        TextButton(onClick = { onDo("remove") }, enabled = !busy) { Text(stringResource(R.string.delete), color = p.red) }
    }
}

/** 添加、编辑一个渠道：选种类、名称、这种渠道要填的、要哪几类通知。 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun NotifyForm(core: Core, host: String, draft: NotifyDraft, onBack: () -> Unit, onSaved: (List<NotifyLine>) -> Unit) {
    BackHandler(onBack = onBack)
    val p = kuai
    val scope = rememberCoroutineScope()
    var name by remember { mutableStateOf(draft.name) }
    var channel by remember { mutableStateOf(draft.channel) }
    // 各种渠道填着的：换来换去都在
    var typed by remember { mutableStateOf(draft.channels.associate { it.key to typedOf(it.cells) }) }
    var kinds by remember { mutableStateOf(draft.kinds.filter { it.on }.map { it.id }) }
    var busy by remember { mutableStateOf(false) }
    // 正在发测试的（转圈画在哪个按钮上）
    var testing by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    var sent by remember { mutableStateOf(false) }
    val picked = draft.channels.firstOrNull { it.key == channel }
    fun filled() = NotifyFilled(draft.id, name, channel, typed[channel].orEmpty(), kinds)
    fun touched() {
        error = null
        sent = false
    }
    fun save() {
        if (busy) return
        touched()
        busy = true
        scope.launch {
            call { core.notifySave(host, filled()) }.fold(onSaved) { error = it.reason() }
            busy = false
        }
    }
    fun test() {
        if (busy) return
        touched()
        busy = true
        testing = true
        scope.launch {
            call { core.notifyTry(host, filled()) }.fold({ sent = true }) { error = it.reason() }
            busy = false
            testing = false
        }
    }
    Column(
        Modifier
            .fillMaxSize()
            .background(p.bg)
            .statusBarsPadding()
            .windowInsetsPadding(WindowInsets.navigationBars.union(WindowInsets.ime)),
    ) {
        TopBar(stringResource(if (draft.id.isEmpty()) R.string.notify_add_title else R.string.notify_edit_title), onBack, close = true)
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState()).wide().padding(horizontal = 16.dp)) {
            Text(stringResource(R.string.notify_type), color = p.mute, fontSize = 13.sp, modifier = Modifier.padding(start = 4.dp, top = 14.dp, bottom = 6.dp))
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                draft.channels.forEach { one ->
                    val on = one.key == channel
                    Box(
                        Modifier
                            .heightIn(min = 40.dp)
                            .clip(RoundedCornerShape(12.dp))
                            .background(if (on) p.accFill else p.surf)
                            .clickable {
                                channel = one.key
                                touched()
                            }
                            .padding(horizontal = 14.dp, vertical = 10.dp),
                    ) { Text(one.name, color = if (on) p.onAcc else p.fg, fontSize = 14.5.sp) }
                }
            }
            FormField(stringResource(R.string.name), name, {
                name = it
                touched()
            }, hint = picked?.unnamed.orEmpty(), mono = false)
            picked?.let { one ->
                val side = remember(one.key) {
                    FormSide(core, host, FieldFrom(one.key.substringBefore('/'), "notify/" + one.key.substringAfter('/'), draft.id), refs = true)
                }
                PluginForm(one.cells, typed[one.key].orEmpty(), side = side) {
                    typed = typed + (one.key to it)
                    touched()
                }
            }
            Text(stringResource(R.string.notify_kinds), color = p.mute, fontSize = 13.sp, modifier = Modifier.padding(start = 4.dp, top = 18.dp, bottom = 6.dp))
            Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(p.surf)) {
                draft.kinds.forEachIndexed { i, one ->
                    if (i > 0) RowLine()
                    SwitchRow(one.name, one.id in kinds, sub = one.plugin.ifEmpty { null }) { on ->
                        kinds = if (on) kinds + one.id else kinds - one.id
                        touched()
                    }
                }
            }
            Spacer(Modifier.height(16.dp))
        }
        // 结果写在按钮上面：表单比屏幕长，写在里面看不到
        ErrorLine(error)
        if (sent) {
            Text(stringResource(R.string.notify_sent), color = p.green, fontSize = 13.sp, modifier = Modifier.padding(horizontal = 18.dp, vertical = 6.dp))
        }
        Column(Modifier.wide().padding(horizontal = 16.dp).padding(top = 8.dp, bottom = 16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            SecondaryButton(stringResource(R.string.notify_send_test), busy = testing, onClick = ::test)
            WideButton(stringResource(if (draft.id.isEmpty()) R.string.add else R.string.save), enabled = true, busy = busy && !testing, onClick = ::save)
        }
    }
}
