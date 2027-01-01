package io.github.finmoor.kuai.ui

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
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
import kotlinx.coroutines.launch

// 主机页的「主机编号」（同电脑版 host_code.rs）。

/** 改编号：边输入边在下面写能不能用。 */
@Composable
internal fun CodeSheet(core: Core, host: String, now: String, onDone: (Boolean) -> Unit) {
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
