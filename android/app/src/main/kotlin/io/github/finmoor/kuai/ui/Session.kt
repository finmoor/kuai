package io.github.finmoor.kuai.ui

import android.content.ClipData
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.platform.ClipEntry
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import io.github.finmoor.kuai.Kuai
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.SessionShow
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.HostStatus
import io.github.finmoor.kuai.core.HostView
import io.github.finmoor.kuai.front.SessionGroup
import io.github.finmoor.kuai.front.SessionRow
import io.github.finmoor.kuai.front.ViewTab
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** 当终端看着这么久的，连上对话也不自己换过去（毫秒）。 */
private const val STAY = 3000L

/** 列表里的这一行和它所在的组（顶栏写「仓库 · 主机」用）。 */
private class Place(val group: SessionGroup, val row: SessionRow)

/** 列表里最后一次见到的样子：会话从列表里没了（结束了）也照样显示顶栏。 */
private class Last(var found: Place? = null)

/** 会话看对话还是看终端（[rememberTalkShow]）。`wants`：选的是对话；`switches`：两样都有，顶栏上能切换。 */
internal class TalkShow(private val picked: MutableState<Boolean?>, val wants: Boolean, val switches: Boolean) {
    fun pick(talk: Boolean) {
        picked.value = talk
    }
}

/** 终端中的 AI 程序关联了对话：终端、对话能切换；没切过的，从「新建对话」开的（`first`）、从「搜索对话」来的
 * （`found`）是对话，别的照设置。休眠（`asleep`：存下的画面和程序存的对话能切换）不改变展示。`known`：知道它是
 * 什么会话了（列表到了）；`talk`：正连着对话。`id` 换了重新算。 */
@Composable
internal fun rememberTalkShow(host: String, id: String, known: Boolean, talk: Boolean, asleep: Boolean, first: Boolean, found: Found?): TalkShow {
    val app = LocalContext.current.applicationContext as Kuai
    val show by app.sessionShow.collectAsState()
    // 这次打开期间切到了哪种（null 是没切过）
    val picked = remember(host, id, found) {
        mutableStateOf(if (found != null) true else if ("$host/$id" in app.asTerm) false else null)
    }
    // 当终端看了一阵的，后来认出它连着对话也不自己换过去；刚才是对话的（断线、常驻进程重启）照旧换回去
    var stays by remember(host, id) { mutableStateOf(false) }
    var talked by remember(host, id) { mutableStateOf(false) }
    val wants = picked.value ?: ((first || show == SessionShow.CHAT) && !stays)
    LaunchedEffect(host, id, known, talk, asleep, wants) {
        when {
            // 休眠着的盖着对话，恢复以后照旧
            (talk || asleep) && wants -> talked = true
            known && !talk && !asleep && !talked -> {
                delay(STAY)
                stays = true
            }
        }
    }
    return TalkShow(picked, wants, talk || asleep)
}

/** 打开的会话：顶栏（返回、程序图标、名字、仓库和主机），下面是对话或终端。`found`：从「搜索对话」来的，显示对话、
 * 停在搜到的那一处。 */
@Composable
fun SessionScreen(
    core: Core,
    host: HostView,
    id: String,
    groups: List<SessionGroup>?,
    found: Found?,
    onChanges: (dir: String, name: String) -> Unit,
    onOpen: (String) -> Unit,
    onHost: () -> Unit,
    onBack: () -> Unit,
) {
    BackHandler(onBack = onBack)
    val last = remember(host.id, id) { Last() }
    groups?.firstNotNullOfOrNull { g -> g.sessions.firstOrNull { it.id == id }?.let { Place(g, it) } }?.let { last.found = it }
    val at = last.found
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    var menu by remember { mutableStateOf(false) }
    var files by remember { mutableStateOf(false) }
    // 顶栏的双圈：这个会话的账号
    var usage by remember { mutableStateOf(false) }
    val quota = rememberQuota(core, host.id, host.status is HostStatus.Connected && at != null, id)
    // 打开着的插件面板
    var panel by remember(host.id, id) { mutableStateOf<ViewTab?>(null) }
    val app = LocalContext.current.applicationContext as Kuai
    val places by app.board.places.collectAsState()
    val panels = places[host.id]?.panels.orEmpty()
    val desk = LocalDesk.current
    val find = remember(host.id, id, found) { ChatFind(found) }
    val details = remember(host.id, id) { Details { panel = it } }
    // 对话和终端换着看（刚重新连上时会自己换一下），两边输入框里没发的字都留着
    val kept = rememberSaveableStateHolder()
    val nav = rememberFileNav(core, host, id)
    // 主机的 kuaid 列得出会话中的文件时「⋯」里才有「文件和网址」；列表刷新时再看一次（连上以后）
    val canFiles = remember(groups) { core.canViewFiles(host.id) }
    LinkHost(nav) {
        Box(Modifier.fillMaxSize().background(kuai.bg)) {
            val row = at?.row
            val talk = row?.talk == true
            val show = rememberTalkShow(host.id, id, row != null, talk, row?.talkSaved == true, row?.chatFirst == true, found)
            val wants = show.wants
            // 插件往输入框里插的字：看着对话的接在草稿后面，别的插进终端
            DisposableEffect(desk, id, talk && wants) {
                val now = id to (talk && wants)
                desk?.looking = now
                onDispose { if (desk?.looking === now) desk.looking = null }
            }
            // 列表还没到时只写主机，「⋯」照常能用
            val bar: @Composable () -> Unit = {
                TopBar(
                    row?.title ?: host.name,
                    onBack,
                    // 有会话号的写会话号（主机在它前一段），长按复制
                    sub = at?.let { it.group.name + " · " + it.row.number.ifEmpty { host.name } },
                    onHoldSub = row?.number?.takeIf { it.isNotEmpty() }?.let { number ->
                        { scope.launch { clipboard.setClipEntry(ClipEntry(ClipData.newPlainText("Kuai", number))) } }
                    },
                    lead = row?.let { { ToolQuota(it.tool, quota) { usage = true } } },
                    mark = row?.runner?.let { { RunnerIcon(it, kuai.mute, 16.dp) } },
                ) {
                    if (show.switches) TalkSwitch(wants) { show.pick(!wants) }
                    if (details.ready) BarButton(R.drawable.ic_panel_right, stringResource(R.string.details)) { details.open = true }
                    BarButton(R.drawable.ic_ellipsis, stringResource(R.string.more)) { menu = true }
                }
            }
            CompositionLocalProvider(LocalChatFind provides find, LocalDetails provides details) {
                // 对话从顶栏下面滚过去；终端一行都不能盖住，排在顶栏下面
                if (at != null && talk && wants) {
                    kept.SaveableStateProvider("talk") {
                        ChatBody(core, host.id, id, row?.tool, onTerminal = { show.pick(false) }, head = bar)
                    }
                } else {
                    Column(Modifier.fillMaxSize().statusBarsPadding()) {
                        bar()
                        // 列表还没到（刚打开、点了通知进来）：不知道该显示对话还是终端。先当终端接上去的话，电脑上的终端会被改成手机的大小
                        if (at == null && !host.listed) {
                            Strip(null, stringResource(R.string.term_connecting), spin = true)
                        } else {
                            kept.SaveableStateProvider("term") { TerminalBody(core, host.id, id, chat = wants) }
                        }
                    }
                }
            }
        }
    }
    if (files) FilesSheet(nav, id) { files = false }
    if (usage) QuotaSheet(quota, onDismiss = { usage = false }) { rememberQuota(core, host.id, host.status is HostStatus.Connected) }
    // 停用了那个插件的收起来
    panel?.takeIf { open -> panels.any { it.key == open.key } }?.let { open ->
        if (desk != null) PluginPanelSheet(core, host.id, id, open, desk) { panel = null }
    }
    if (menu) {
        SessionMenu(
            core,
            host.id,
            id,
            at?.row?.title ?: "",
            runner = at?.row?.runner,
            find = find,
            panels = panels,
            onDismiss = { menu = false },
            onPanel = {
                menu = false
                panel = it
            },
            onChanges = { dir ->
                menu = false
                onChanges(dir, at?.group?.name ?: dir.trimEnd('/', '\\').substringAfterLast('/').substringAfterLast('\\'))
            },
            onFiles = if (canFiles) {
                {
                    menu = false
                    files = true
                }
            } else {
                null
            },
            onBrowse = {
                menu = false
                nav.browse()
            },
            hostRow = {
                HostLine(core, host) {
                    menu = false
                    onHost()
                }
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
