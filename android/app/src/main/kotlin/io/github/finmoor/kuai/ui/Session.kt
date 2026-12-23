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
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.UriHandler
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.Kuai
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.SessionShow
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.TermLink
import io.github.finmoor.kuai.core.HostView
import io.github.finmoor.kuai.front.SessionGroup
import io.github.finmoor.kuai.front.SessionRow
import io.github.finmoor.kuai.front.ViewTab

/** 列表里的这一行和它所在的组（顶栏写「仓库 · 主机」用）。 */
private class Found(val group: SessionGroup, val row: SessionRow)

/** 列表里最后一次见到的样子：会话从列表里没了（结束了）也照样显示顶栏。 */
private class Last(var found: Found? = null)

/** 打开的会话：顶栏（返回、程序图标、名字、仓库和主机），下面是对话或终端。 */
@Composable
fun SessionScreen(
    core: Core,
    host: HostView,
    id: String,
    groups: List<SessionGroup>?,
    onChanges: (dir: String, name: String) -> Unit,
    onOpen: (String) -> Unit,
    onBack: () -> Unit,
) {
    BackHandler(onBack = onBack)
    val last = remember(host.id, id) { Last() }
    groups?.firstNotNullOfOrNull { g -> g.sessions.firstOrNull { it.id == id }?.let { Found(g, it) } }?.let { last.found = it }
    val found = last.found
    var menu by remember { mutableStateOf(false) }
    var files by remember { mutableStateOf(false) }
    // 打开着的插件面板
    var panel by remember(host.id, id) { mutableStateOf<ViewTab?>(null) }
    // 会话中打开文件、网址：对话里的链接、终端里长按都经它，打开的页叠在会话上（会话照常连着）
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    val app = context.applicationContext as Kuai
    val show by app.sessionShow.collectAsState()
    val places by app.board.places.collectAsState()
    val panels = places[host.id]?.panels.orEmpty()
    val desk = LocalDesk.current
    // 这次打开期间切到了哪种（null 是没切过）
    var picked by remember(host.id, id) { mutableStateOf<Boolean?>(null) }
    val nav = remember(host.id, id) { FileNav(core, host.id, host.name, id, scope, context) }
    SideEffect { nav.desk = desk }
    var held by remember(host.id, id) { mutableStateOf<TermLink?>(null) }
    val hold = remember(nav) { { url: String -> held = core.heldLink(host.id, url) } }
    val links = remember(nav) { object : UriHandler { override fun openUri(uri: String) = nav.openLink(uri) } }
    // 主机的 kuaid 列得出会话中的文件时才有顶栏「文件」；列表刷新时再看一次（连上以后）
    val canFiles = remember(groups) { core.canViewFiles(host.id) }
    CompositionLocalProvider(LocalFileNav provides nav, LocalUriHandler provides links, LocalLinkHold provides hold) {
        Box(Modifier.fillMaxSize()) {
            Column(Modifier.fillMaxSize().background(kuai.bg).statusBarsPadding()) {
                // 终端中的 AI 程序关联了对话：终端、对话能切换；没切过的，从「新建对话」开的是对话，别的照设置。
                // 休眠不改变展示：存下的画面和程序存的对话照样能切换
                val row = found?.row
                val talk = row?.talk == true
                val wants = picked ?: (row?.chatFirst == true || show == SessionShow.CHAT)
                val switches = talk || row?.talkSaved == true
                // 插件往输入框里插的字：看着对话的接在草稿后面，别的插进终端
                DisposableEffect(desk, id, talk && wants) {
                    val now = id to (talk && wants)
                    desk?.looking = now
                    onDispose { if (desk?.looking === now) desk.looking = null }
                }
                Header(found, host.name, onBack, if (canFiles) ({ files = true }) else null, if (switches) wants else null, { picked = !wants }) { menu = true }
                when {
                    // 列表还没到（刚打开、点了通知进来）：不知道该显示对话还是终端。先当终端接上去的话，电脑上的终端会被改成手机的大小
                    found == null && !host.listed -> Strip(null, stringResource(R.string.term_connecting), spin = true)
                    talk && wants -> ChatBody(core, host.id, id, row?.tool, onTerminal = { picked = false })
                    else -> TerminalBody(core, host.id, id, chat = wants)
                }
            }
            nav.pages.lastOrNull()?.let { FilePageHost(nav, it) }
        }
    }
    if (files) FilesSheet(nav, id) { files = false }
    held?.let { PressSheet(nav, it) { held = null } }
    // 停用了那个插件的收起来
    panel?.takeIf { open -> panels.any { it.key == open.key } }?.let { open ->
        if (desk != null) PluginPanelSheet(core, host.id, id, open, desk) { panel = null }
    }
    if (menu) {
        SessionMenu(
            core,
            host.id,
            id,
            found?.row?.title ?: "",
            panels = panels,
            onDismiss = { menu = false },
            onPanel = {
                menu = false
                panel = it
            },
            onChanges = { dir ->
                menu = false
                onChanges(dir, found?.group?.name ?: dir.trimEnd('/', '\\').substringAfterLast('/').substringAfterLast('\\'))
            },
            onBrowse = {
                menu = false
                nav.browse()
            },
            onOpen = {
                menu = false
                onOpen(it)
            },
        ) {
            menu = false
            onBack()
        }
    }
}

/** 顶栏。横屏时矮一些、名字和「仓库 · 主机」排在一行，输入法弹出着时收起。 */
@Composable
private fun Header(
    found: Found?,
    hostName: String,
    onBack: () -> Unit,
    onFiles: (() -> Unit)?,
    // 能在终端、对话之间切换时：现在显示的是不是对话
    talk: Boolean?,
    onTalk: () -> Unit,
    onMenu: () -> Unit,
) {
    if (headerHidden()) return
    val p = kuai
    val back = stringResource(R.string.back)
    val land = isLandscape()
    Row(
        // 两行字：系统字号调大时跟着变高，不裁掉第二行
        Modifier.fillMaxWidth().heightIn(min = if (land) 48.dp else 56.dp).padding(start = 4.dp, end = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Box(
            Modifier.size(if (land) 44.dp else 48.dp).clip(CircleShape).clickable(onClick = onBack).semantics { contentDescription = back },
            contentAlignment = Alignment.Center,
        ) {
            Ico(R.drawable.ic_arrow_left, p.fg)
        }
        if (found != null) {
            val row = found.row
            ToolTile(row.tool, row.state, terminal = false, size = if (land) 28.dp else 32.dp, radius = if (land) 9.dp else 10.dp)
            val place = found.group.name + " · " + hostName
            if (land) {
                Row(Modifier.weight(1f), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    Text(
                        row.title,
                        color = p.fg,
                        fontSize = 15.5.sp,
                        fontWeight = FontWeight.SemiBold,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.alignByBaseline().weight(1f, fill = false),
                    )
                    Text(
                        place,
                        color = p.mute,
                        fontSize = 12.5.sp,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.alignByBaseline().weight(1f, fill = false),
                    )
                }
            } else {
                Column(Modifier.weight(1f)) {
                    Text(
                        row.title,
                        color = p.fg,
                        fontSize = 16.sp,
                        fontWeight = FontWeight.SemiBold,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(place, color = p.mute, fontSize = 12.5.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
        } else {
            // 列表还没到：先只写主机，「⋯」照常能用
            Text(hostName, color = p.mute, fontSize = 14.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
        }
        when (talk) {
            true -> BarButton(R.drawable.ic_terminal, stringResource(R.string.switch_to_terminal), onClick = onTalk)
            false -> BarButton(R.drawable.ic_message_square, stringResource(R.string.switch_to_chat), onClick = onTalk)
            null -> {}
        }
        if (onFiles != null) BarButton(R.drawable.ic_files, stringResource(R.string.files_and_links), onClick = onFiles)
        val more = stringResource(R.string.more)
        Box(
            Modifier.size(44.dp).clip(CircleShape).clickable(onClick = onMenu).semantics { contentDescription = more },
            contentAlignment = Alignment.Center,
        ) {
            Ico(R.drawable.ic_ellipsis_vertical, p.fg, size = 22.dp)
        }
    }
}
