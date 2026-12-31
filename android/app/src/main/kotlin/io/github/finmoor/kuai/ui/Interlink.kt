package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.front.InterlinkPage
import kotlinx.coroutines.launch

// 「此主机 › 会话互联」（同电脑版 interlink_page.rs）：此主机的编号，和它的主机列表里各台的编号。

@Composable
internal fun InterlinkScreen(core: Core, host: String, name: String, live: Boolean, onBack: () -> Unit) {
    BackHandler(onBack = onBack)
    var page by remember { mutableStateOf<InterlinkPage?>(null) }
    var turn by remember { mutableIntStateOf(0) }
    var editing by remember { mutableStateOf(false) }
    LaunchedEffect(host, live, turn) { page = call { core.interlink(host) }.getOrNull() }
    val scroll = rememberScrollState()
    Page(head = { TopBar(stringResource(R.string.interlink), onBack, sub = name) }) { pad ->
        Rolling(pad, scroll) {
            val now = page ?: return@Rolling
            ValueRow(stringResource(R.string.host_code), now.code, sub = now.note, onClick = if (live) ({ editing = true }) else null)
            if (now.hosts.isNotEmpty()) {
                SectionLabel(stringResource(R.string.other_hosts))
                now.hosts.forEach { one -> ValueRow(one.name, one.code, sub = one.note.ifEmpty { null }) }
            }
            Spacer(Modifier.height(18.dp))
        }
    }
    if (editing) {
        CodeSheet(core, host, page?.code.orEmpty()) { changed ->
            editing = false
            if (changed) turn++
        }
    }
}

/** 改编号：边输入边在下面写能不能用。 */
@Composable
private fun CodeSheet(core: Core, host: String, now: String, onDone: (Boolean) -> Unit) {
    val p = kuai
    val scope = rememberCoroutineScope()
    var text by remember { mutableStateOf(now) }
    var error by remember { mutableStateOf<String?>(null) }
    val said = remember(text) { core.codeCheck(host, text) }
    Sheet({ onDone(false) }, stringResource(R.string.host_code), scroll = true) {
        Column(Modifier.padding(horizontal = EDGE)) {
            Prompted(text, secret = false, latin = true) {
                text = it
                error = null
            }
            Text(error ?: said.note, color = if (said.ok && error == null) p.mute else p.bad, fontSize = 14.sp, lineHeight = 20.sp, modifier = Modifier.padding(top = 8.dp))
        }
        Btns {
            Btn(stringResource(R.string.cancel), Modifier.weight(1f)) { onDone(false) }
            Btn(stringResource(R.string.save), Modifier.weight(1f), Kind.MAIN, enabled = said.ok) {
                scope.launch { call { core.setCode(host, text) }.fold({ onDone(true) }, { error = it.reason() }) }
            }
        }
    }
}
