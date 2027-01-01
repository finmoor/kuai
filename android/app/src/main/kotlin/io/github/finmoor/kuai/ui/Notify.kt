package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.height
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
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
fun NotifyScreen(core: Core, host: String, live: Boolean, onBack: () -> Unit) {
    val p = kuai
    val scope = rememberCoroutineScope()
    var list by remember { mutableStateOf<List<NotifyLine>?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    // 刚往哪个发成了测试通知
    var sent by remember { mutableStateOf<String?>(null) }
    // 要删除的，和别的主机跟着删的那句
    var removing by remember { mutableStateOf<Pair<NotifyLine, String>?>(null) }
    // 点开了哪个渠道的菜单
    var menu by remember { mutableStateOf<String?>(null) }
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
    // 别的主机上改的同步过来：重读
    val turn = syncTurn(host)
    LaunchedEffect(host, turn, live) { call { core.notifyList(host) }.fold({ list = it; error = null }, { error = it.reason() }) }
    editing?.let { draft ->
        NotifyForm(core, host, draft, onBack = { editing = null }) {
            list = it
            sent = null
            editing = null
        }
        return
    }
    BackHandler(onBack = onBack)
    Page(head = { TopBar(stringResource(R.string.notify), onBack) }) { pad ->
        Rolling(pad) {
            Lead(stringResource(R.string.notify_sub))
            ErrorLine(error)
            val rows = list
            if (rows == null) {
                if (error == null) Waiting(stringResource(R.string.reading))
                return@Rolling
            }
            if (rows.isEmpty()) Lead(stringResource(R.string.notify_none))
            rows.forEach { line ->
                val note = if (sent == line.id) stringResource(R.string.notify_sent) else line.note
                RowItem(
                    line.name,
                    sub = listOf(line.channel, line.kinds, note).filter { it.isNotEmpty() }.joinToString("\n"),
                    subLines = 6,
                    off = line.usable && !line.enabled,
                    onLong = { menu = line.id },
                    onClick = { menu = line.id },
                ) {
                    // 启用着的不写
                    Tail(
                        line.state.takeUnless { line.tone == "ok" }.orEmpty(),
                        when (line.tone) {
                            "warn" -> p.wait
                            "bad" -> p.bad
                            else -> p.mute
                        },
                    )
                }
            }
            Spacer(Modifier.height(18.dp))
            RowItem(stringResource(R.string.notify_add), icon = R.drawable.ic_plus, enabled = !busy, onClick = { edit("") }) { if (busy) Sticks(20.dp) }
        }
    }
    list?.firstOrNull { it.id == menu }?.let { line ->
        val pick = { go: () -> Unit ->
            menu = null
            go()
        }
        Sheet({ menu = null }, line.name, scroll = true) {
            if (line.usable) {
                MenuRow(R.drawable.ic_bell, stringResource(R.string.notify_test)) { pick { test(line.id) } }
                MenuRow(R.drawable.ic_pen, stringResource(R.string.notify_edit)) { pick { edit(line.id) } }
                MenuRow(if (line.enabled) R.drawable.ic_power else R.drawable.ic_play, stringResource(if (line.enabled) R.string.disable else R.string.enable)) {
                    pick { run { core.notifyToggle(host, line.id) } }
                }
                MenuSep()
            }
            MenuRow(R.drawable.ic_trash, stringResource(R.string.delete), danger = true) {
                pick { scope.launch { removing = line to call { core.alsoGoneOn(host) }.getOrDefault("") } }
            }
        }
    }
    removing?.let { (line, also) ->
        Confirm(
            stringResource(R.string.notify_remove_title),
            listOf(stringResource(R.string.notify_remove_body, line.name), also).filter { it.isNotEmpty() }.joinToString("\n"),
            stringResource(R.string.delete),
            onDismiss = { removing = null },
        ) {
            removing = null
            run { core.notifyRemove(host, line.id) }
        }
    }
}

/** 添加、编辑一个渠道：选种类、名称、这种渠道要填的、要哪几类通知。 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun NotifyForm(core: Core, host: String, draft: NotifyDraft, onBack: () -> Unit, onSaved: (List<NotifyLine>) -> Unit) {
    BackHandler(onBack = onBack)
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
    Page(
        head = { TopBar(stringResource(if (draft.id.isEmpty()) R.string.notify_add_title else R.string.notify_edit_title), onBack, close = true) },
        foot = {
            // 结果写在按钮上面：表单比屏幕长，写在里面看不到
            FootColumn(if (sent && error == null) stringResource(R.string.notify_sent) else "", error) {
                Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    Btn(stringResource(R.string.notify_send_test), Modifier.weight(1f), Kind.SOFT, wide = true, busy = testing, onClick = ::test)
                    Btn(stringResource(if (draft.id.isEmpty()) R.string.add else R.string.save), Modifier.weight(1f), Kind.MAIN, wide = true, busy = busy && !testing, onClick = ::save)
                }
            }
        },
    ) { pad ->
        FormBody(pad) {
            FieldName(stringResource(R.string.type_label))
            FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                draft.channels.forEach { one ->
                    Tag(one.name, one.key == channel, boxed = true) {
                        channel = one.key
                        touched()
                    }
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
            Column(Modifier.outdent()) {
                SectionLabel(stringResource(R.string.notify_kinds))
                draft.kinds.forEach { one ->
                    SwitchRow(one.name, one.id in kinds, sub = one.plugin.ifEmpty { null }) { on ->
                        kinds = if (on) kinds + one.id else kinds - one.id
                        touched()
                    }
                }
            }
        }
    }
}
