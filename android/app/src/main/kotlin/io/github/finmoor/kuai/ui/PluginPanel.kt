package io.github.finmoor.kuai.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.UriHandler
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.ViewWhat
import io.github.finmoor.kuai.front.ViewTab

/** 网页、终端没说多高的 */
private val PANE = 240.dp

/** 会话的一个面板（清单里的 `[[panel]]`）：从会话的「⋯」打开的弹层，内容同插件的页面。 */
@Composable
internal fun PluginPanelSheet(core: Core, host: String, session: String, tab: ViewTab, desk: PluginDesk, onDismiss: () -> Unit) {
    val p = kuai
    val feed = remember { ViewFeed() }
    val handle = remember { core.openView(host, ViewWhat.Panel(tab.key, session), "", feed) }
    DisposableEffect(handle) { onDispose { handle.close() } }
    val state by feed.now.collectAsState()
    val drawn = state.drawn
    val ui = remember(handle) { ViewUi(handle, desk, onDismiss) }
    val links = remember(desk) { object : UriHandler { override fun openUri(uri: String) = desk.nav.openLink(uri) } }
    var turn by remember { mutableIntStateOf(0) }
    // 打开了文件、本机网页：在弹层下面，收起弹层
    val pages = desk.nav.pages.size
    val before = remember { pages }
    LaunchedEffect(pages) { if (pages > before) onDismiss() }
    // 提示、进度画在弹层里：主界面的被盖住了
    DisposableEffect(desk) {
        desk.covers++
        onDispose { desk.covers-- }
    }
    val most = LocalConfiguration.current.screenHeightDp.dp * 0.72f
    // 里面是一张张卡片：底色同页面
    Sheet(onDismiss, p.bg) {
        Row(
            Modifier.padding(start = 18.dp, end = 18.dp, top = 8.dp, bottom = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            PluginIcon(tab.icon, "panel", p.mute)
            Text(
                drawn?.title?.ifEmpty { null } ?: tab.name,
                color = p.fg,
                fontSize = 18.sp,
                fontWeight = FontWeight.SemiBold,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f, fill = false),
            )
            Text(tab.plugin, color = p.mute, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        DeskLayer(desk)
        if (drawn != null && state.lost) Strip(null, stringResource(R.string.term_connecting), spin = true)
        CompositionLocalProvider(LocalUriHandler provides links) {
            when {
                state.error.isNotEmpty() -> Row(
                    Modifier.fillMaxWidth().padding(start = 18.dp, end = 8.dp, top = 6.dp, bottom = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        stringResource(R.string.read_failed, state.error),
                        color = p.mute,
                        fontSize = 14.5.sp,
                        lineHeight = 21.sp,
                        modifier = Modifier.weight(1f),
                    )
                    TextLink(stringResource(R.string.retry)) { handle.retry() }
                }
                drawn == null -> Row(
                    Modifier.padding(horizontal = 18.dp, vertical = 16.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Spinner(16.dp)
                    Text(stringResource(if (state.lost) R.string.term_connecting else R.string.reading), color = p.mute, fontSize = 14.5.sp)
                }
                else -> Column(Modifier.imePadding()) {
                    val web = drawn.web
                    val pane = Modifier.fillMaxWidth().padding(horizontal = 16.dp).clip(RoundedCornerShape(14.dp))
                    when {
                        web != null -> Box(pane.height(if (web.height > 0u) web.height.toInt().dp else PANE)) {
                            PluginWeb(core, host, drawn.view, web, turn, onUrl = {}) { turn++ }
                        }
                        drawn.terminal.isNotEmpty() -> Column(pane.height(PANE)) {
                            key(drawn.terminal) { TerminalBody(core, host, drawn.terminal, files = false) }
                        }
                        drawn.blocks.isNotEmpty() -> ViewBlocks(
                            ui,
                            drawn.blocks,
                            state.ready,
                            Modifier.weight(1f, fill = false).heightIn(max = most),
                            rememberLazyListState(),
                            PaddingValues(start = 16.dp, end = 16.dp, bottom = 12.dp),
                        )
                        drawn.buttons.isEmpty() -> Text(
                            stringResource(R.string.no_content),
                            color = p.mute,
                            fontSize = 14.5.sp,
                            modifier = Modifier.padding(horizontal = 18.dp, vertical = 14.dp),
                        )
                    }
                    if (drawn.attempt > 0u) Strip(null, stringResource(R.string.plugin_restarting), spin = true, trailing = drawn.trying)
                    if (drawn.buttons.isNotEmpty()) {
                        Box(Modifier.alpha(if (state.ready) 1f else 0.5f).padding(start = 16.dp, end = 16.dp, top = 8.dp, bottom = 4.dp)) {
                            ButtonRows(drawn.buttons, ui, state.ready)
                        }
                    }
                    ui.Overlays(state.ready)
                }
            }
        }
    }
}
