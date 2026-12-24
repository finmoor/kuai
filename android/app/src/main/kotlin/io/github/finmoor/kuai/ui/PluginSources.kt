package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.PluginStore
import io.github.finmoor.kuai.front.SourceRow
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch

/** 「插件源」页上做的几样；离开那一页，正在添加的接着做，填着的地址还在。 */
internal class SourceActs(val store: PluginStore, private val scope: CoroutineScope) {
    var adding by mutableStateOf(false)
    var url by mutableStateOf("")

    /** 正在读填着的那一个 */
    var reading by mutableStateOf(false)

    /** 没加成的原因 */
    var bad by mutableStateOf<String?>(null)
    private var removing by mutableStateOf(false)

    /** 写在页上：没移除成，关掉弹层以后没加成 */
    var error by mutableStateOf<String?>(null)

    /** 主机读得到插件才加。 */
    fun add() {
        val from = url.trim()
        if (reading || from.isEmpty()) return
        reading = true
        bad = null
        scope.launch {
            call { store.addSource(from) }.fold({
                url = ""
                adding = false
            }) {
                bad = it.reason()
                if (!adding) error = bad
            }
            reading = false
        }
    }

    fun remove(url: String) {
        if (removing) return
        removing = true
        error = null
        scope.launch {
            call { store.removeSource(url) }.onFailure { error = it.reason() }
            removing = false
        }
    }
}

/** 「插件源」（同网页的对话框）：插件库里的插件来自哪些 git 仓库。官方的内置，别人的在这里添加、移除。`turn` 变了重新画。 */
@Composable
internal fun SourcesScreen(acts: SourceActs, turn: Int, host: String, live: Boolean, onRead: () -> Unit, onBack: () -> Unit) {
    BackHandler(onBack = onBack)
    val p = kuai
    val rows = remember(turn) { acts.store.sources(zoneMinutes()) }
    val reading = remember(turn) { acts.store.reading() }
    var open by rememberSaveable { mutableStateOf<String?>(null) }
    var asking by remember { mutableStateOf<SourceRow?>(null) }
    Column(Modifier.fillMaxSize().background(p.bg).statusBarsPadding().navigationBarsPadding()) {
        TitleBar(stringResource(R.string.plugin_sources), host, onBack)
        Column(Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState())) {
            Column(Modifier.wide()) {
                ErrorLine(acts.error)
                if (rows.isEmpty()) {
                    Text(
                        stringResource(if (live) R.string.reading else R.string.host_not_connected),
                        color = p.mute,
                        fontSize = 14.sp,
                        modifier = Modifier.padding(horizontal = 20.dp, vertical = 12.dp),
                    )
                } else {
                    Group {
                        rows.forEachIndexed { index, row ->
                            if (index > 0) RowLine(start = 68.dp)
                            SourceLine(row, live, reading, onRead) { open = row.url }
                        }
                    }
                }
                Text(
                    stringResource(R.string.plugin_sources_note),
                    color = p.mute,
                    fontSize = 13.sp,
                    lineHeight = 19.sp,
                    modifier = Modifier.padding(horizontal = 20.dp, vertical = 14.dp),
                )
            }
        }
        Box(Modifier.wide().padding(start = 16.dp, end = 16.dp, top = 10.dp, bottom = 12.dp)) {
            WideButton(stringResource(R.string.plugin_source_add), enabled = live, busy = false) {
                acts.error = null
                acts.adding = true
            }
        }
    }
    rows.firstOrNull { it.url == open }?.let { row ->
        SourceMenu(row, live, onDismiss = { open = null }) {
            open = null
            if (row.ask == null) acts.remove(row.url) else asking = row
        }
    }
    asking?.let { row ->
        val ask = row.ask ?: return@let
        Confirm(ask.title, ask.body, ask.button, onDismiss = { asking = null }) {
            asking = null
            acts.remove(row.url)
        }
    }
    if (acts.adding) AddSource(acts, live) { acts.adding = false }
}

/** 一个源：名字，几个插件、什么时候读的；没读成的是原因和「重试」。长的在菜单里看全。 */
@Composable
private fun SourceLine(row: SourceRow, live: Boolean, reading: Boolean, onRead: () -> Unit, onClick: () -> Unit) {
    val p = kuai
    Row(
        Modifier.fillMaxWidth().clickable(onClick = onClick).heightIn(min = 64.dp).padding(start = 14.dp, end = 12.dp, top = 8.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        IconTile { Ico(if (row.removable) R.drawable.ic_folder_git_2 else R.drawable.ic_package, it, size = 20.dp) }
        Column(Modifier.weight(1f)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    row.label,
                    color = p.fg,
                    fontSize = 15.5.sp,
                    fontWeight = FontWeight.Medium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f, fill = false),
                )
                if (row.chip.isNotEmpty()) {
                    Text(
                        row.chip,
                        color = p.mute,
                        fontSize = 12.sp,
                        maxLines = 1,
                        modifier = Modifier.clip(RoundedCornerShape(9.dp)).background(p.high).padding(horizontal = 7.dp, vertical = 1.dp),
                    )
                }
            }
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    row.note,
                    color = if (row.bad) p.red else p.mute,
                    fontSize = 13.sp,
                    lineHeight = 18.sp,
                    maxLines = 4,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                if (row.bad && reading) Spinner(16.dp)
                if (row.bad && !reading && live) TextLink(stringResource(R.string.retry), onRead)
            }
        }
        Ico(R.drawable.ic_ellipsis_vertical, p.dim, size = 18.dp)
    }
}

@Composable
private fun SourceMenu(row: SourceRow, live: Boolean, onDismiss: () -> Unit, onRemove: () -> Unit) {
    val p = kuai
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    Sheet(onDismiss) {
        Column(Modifier.padding(horizontal = 18.dp, vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(row.label, color = p.fg, fontSize = 17.sp, fontWeight = FontWeight.SemiBold)
            Text(row.url, color = p.mute, fontSize = 13.sp, lineHeight = 18.sp, fontFamily = FontFamily.Monospace)
            if (row.bad) {
                SelectionContainer { Text(row.note, color = p.red, fontSize = 13.sp, lineHeight = 19.sp) }
            }
        }
        MenuRow(R.drawable.ic_copy, stringResource(R.string.copy_address)) {
            copyText(clipboard, scope, row.url)
            onDismiss()
        }
        if (row.removable && live) MenuRow(R.drawable.ic_x, stringResource(R.string.remove), danger = true, onClick = onRemove)
    }
}

/** 添加：填 git 地址。读不到的原因写在下面，填的留着。 */
@Composable
private fun AddSource(acts: SourceActs, live: Boolean, onDismiss: () -> Unit) {
    val p = kuai
    Sheet(onDismiss, color = p.bg) {
        Column(Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState()).padding(horizontal = 16.dp)) {
            Text(
                stringResource(R.string.plugin_source_add),
                color = p.fg,
                fontSize = 18.sp,
                fontWeight = FontWeight.SemiBold,
                modifier = Modifier.padding(start = 4.dp, end = 4.dp, top = 6.dp),
            )
            FormField(
                stringResource(R.string.plugin_source_url),
                acts.url,
                onChange = {
                    if (!acts.reading) {
                        acts.url = it
                        acts.bad = null
                    }
                },
                hint = stringResource(R.string.plugin_source_url_hint),
            )
            val bad = acts.bad
            SelectionContainer {
                Text(
                    bad ?: stringResource(R.string.plugin_source_add_note),
                    color = if (bad == null) p.mute else p.red,
                    fontSize = 13.sp,
                    lineHeight = 19.sp,
                    modifier = Modifier.padding(start = 4.dp, end = 4.dp, top = 8.dp),
                )
            }
        }
        Row(Modifier.padding(start = 16.dp, end = 16.dp, top = 16.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Box(Modifier.weight(1f)) { PlainButton(stringResource(R.string.cancel), on = true, onClick = onDismiss) }
            Box(Modifier.weight(1f)) {
                if (acts.reading) {
                    PlainButton(stringResource(R.string.reading), on = false, busy = true) {}
                } else {
                    WideButton(stringResource(R.string.add), enabled = live && acts.url.isNotBlank(), busy = false, onClick = acts::add)
                }
            }
        }
    }
}
