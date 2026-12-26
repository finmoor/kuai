package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.Kuai
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.SessionShow
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.HostStatus
import io.github.finmoor.kuai.core.HostView
import io.github.finmoor.kuai.front.ArchiveGroup
import io.github.finmoor.kuai.front.ArchivedRow
import kotlinx.coroutines.launch

/** 一组在界面状态里的记法：种类加路径。 */
internal fun ArchiveGroup.id(): String = kind.name + key

/** 「已归档」页：有归档的仓库，最近归档的在前，临时会话在最后；点一个看它的归档。 */
@Composable
fun ArchivesScreen(groups: List<ArchiveGroup>, onBack: () -> Unit, onOpen: (ArchiveGroup) -> Unit) {
    BackHandler(onBack = onBack)
    val p = kuai
    Column(Modifier.fillMaxSize().background(p.bg).statusBarsPadding()) {
        TopBar(stringResource(R.string.archived), onBack)
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState()).wide()) {
            if (groups.isEmpty()) {
                Blank(R.drawable.ic_archive, stringResource(R.string.no_archives))
            } else {
                groups.forEach { group -> RowItem(group.name, onClick = { onOpen(group) }) { Tail(group.rows.size.toString()) } }
            }
            Spacer(Modifier.height(24.dp).navigationBarsPadding())
        }
    }
}

/** 一个仓库（目录、临时会话）的归档，新的在前；点一条看它存下的内容（[ArchiveScreen]）。 */
@Composable
fun ArchiveGroupScreen(group: ArchiveGroup, onBack: () -> Unit, onRow: (ArchivedRow) -> Unit) {
    BackHandler(onBack = onBack)
    val p = kuai
    Column(Modifier.fillMaxSize().background(p.bg).statusBarsPadding()) {
        TopBar(group.name, onBack)
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState()).wide()) {
            group.rows.forEach { row ->
                RowItem(
                    row.title,
                    sub = row.reason,
                    beside = row.runner?.let { { Box(Modifier.padding(start = 8.dp)) { RunnerIcon(it, p.dim, 15.dp) } } },
                    onClick = { onRow(row) },
                ) {
                    Tail(whenText(row.ended))
                    Glyph(toolIcon(row.tool))
                }
            }
            Spacer(Modifier.height(24.dp).navigationBarsPadding())
        }
    }
}

/** 一条归档：存下的对话或最后的终端画面（只看）；底栏写原因和结束时间，「删除…」「继续」。继续开出的会话
 * 交给 `onOpen`。`found`：从「搜索对话」来的，显示对话、停在搜到的那一处。 */
@Composable
fun ArchiveScreen(
    core: Core,
    host: HostView,
    group: ArchiveGroup,
    row: ArchivedRow,
    found: Found?,
    onBack: () -> Unit,
    onOpen: (String) -> Unit,
) {
    BackHandler(onBack = onBack)
    val p = kuai
    val scope = rememberCoroutineScope()
    var canContinue by remember(row.id) { mutableStateOf(false) }
    // 它的运行环境用不了（插件停用、没装）
    var lacking by remember(row.id) { mutableStateOf(false) }
    var busy by remember(row.id) { mutableStateOf(false) }
    var error by remember(row.id) { mutableStateOf<String?>(null) }
    LaunchedEffect(host.status is HostStatus.Connected) { error = null }
    var deleting by remember(row.id) { mutableStateOf(false) }
    LaunchedEffect(row.id) {
        canContinue = call { core.canContinue(host.id, row.id) }.getOrDefault(false)
    }
    // 归档不改变展示：没切过的，从「新建对话」开的是对话，别的照设置；全屏的 AI 程序只存下最后一屏，只显示对话
    val show by (LocalContext.current.applicationContext as Kuai).sessionShow.collectAsState()
    var picked by remember(row.id, found) { mutableStateOf(if (found != null) true else null) }
    val wants = picked ?: (row.chatFirst || show == SessionShow.CHAT)
    val find = remember(row.id, found) { ChatFind(found) }
    var menu by remember { mutableStateOf(false) }
    val readable = row.transcript || row.talkSaved
    LinkHost(rememberFileNav(core, host, "archive:" + row.id)) {
        Column(Modifier.fillMaxSize().background(p.bg).statusBarsPadding()) {
            TopBar(
                row.title,
                onBack,
                sub = listOf(stringResource(R.string.archived), group.name, host.name).joinToString(" · "),
                lead = { Ico(toolIcon(row.tool), p.mute, 20.dp) },
                mark = row.runner?.let { { RunnerIcon(it, p.mute, 16.dp) } },
            ) {
                // 存下的画面和对话能切换时
                if (row.talkSaved) TalkSwitch(wants) { picked = !wants }
                if (readable) BarButton(R.drawable.ic_ellipsis, stringResource(R.string.more)) { menu = true }
            }
            // 底栏让开了导航条：里面的对话、终端不再让
            Box(Modifier.weight(1f).fillMaxWidth().consumeWindowInsets(WindowInsets.navigationBars)) {
                CompositionLocalProvider(LocalChatFind provides find) {
                    ArchiveScreenBody(core, host.id, row.id, row.transcript || row.talkSaved && wants)
                }
            }
            error?.let { Strip(R.drawable.ic_triangle_alert, it) }
            // 开着它的插件不在了：继续不了，先写这个
            row.runner?.takeIf { canContinue }?.let { runner ->
                LackLines(core, host.id, listOf(runner.key), Modifier.padding(start = 20.dp, end = 20.dp, bottom = 10.dp)) {
                    listOfNotNull(core.runnerLack(host.id, runner.key)).also { lacking = it.isNotEmpty() }
                }
            }
            Column(Modifier.navigationBarsPadding().wide().padding(start = 20.dp, end = 20.dp, top = 8.dp, bottom = 16.dp)) {
                val about = listOf(row.reason, stringResource(R.string.ended_at, whenText(row.ended))).filter { it.isNotEmpty() }
                Text(
                    about.joinToString(" · "),
                    color = p.mute,
                    fontSize = 14.sp,
                    lineHeight = 20.sp,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.padding(horizontal = 4.dp),
                )
                Row(Modifier.padding(top = 10.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    Btn(stringResource(R.string.delete_ellipsis), Modifier.weight(1f)) { deleting = true }
                    if (canContinue && !lacking) {
                        Btn(stringResource(R.string.continue_label), Modifier.weight(1f), Kind.MAIN, busy = busy) {
                            busy = true
                            scope.launch {
                                call { core.continueArchive(host.id, row.id) }.fold({ onOpen(it) }, { error = it.reason(); busy = false })
                            }
                        }
                    }
                }
            }
        }
    }
    if (menu) RecordMenu(core, host.id, "archive:" + row.id, find) { menu = false }
    if (deleting) {
        Confirm(
            title = stringResource(R.string.delete_archive_title),
            body = stringResource(R.string.delete_archive_body),
            action = stringResource(R.string.delete),
            onDismiss = { deleting = false },
        ) {
            deleting = false
            scope.launch {
                call { core.deleteArchive(host.id, row.id) }.fold({ onBack() }, { error = it.reason() })
            }
        }
    }
}

/** 顶栏里终端、对话之间的切换：图标是要换去的那种。 */
@Composable
internal fun TalkSwitch(talk: Boolean, onClick: () -> Unit) {
    if (talk) {
        BarButton(R.drawable.ic_terminal, stringResource(R.string.switch_to_terminal), onClick = onClick)
    } else {
        BarButton(R.drawable.ic_message_square, stringResource(R.string.switch_to_chat), onClick = onClick)
    }
}
