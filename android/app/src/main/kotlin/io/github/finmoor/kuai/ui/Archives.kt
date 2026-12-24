package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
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
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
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
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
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
import io.github.finmoor.kuai.front.GroupKind
import io.github.finmoor.kuai.front.Tool
import kotlinx.coroutines.launch

/** 一组在界面状态里的记法：种类加路径。 */
internal fun ArchiveGroup.id(): String = kind.name + key

/** 首页会话列表末尾那一行：已归档，后面是一共几条。归档都在它里面，首页只列有会话的仓库。 */
@Composable
fun ArchivesLine(count: Int, onClick: () -> Unit) {
    val p = kuai
    Row(
        Modifier
            .padding(start = 12.dp, end = 12.dp, top = 20.dp)
            .fillMaxWidth()
            .clip(RoundedCornerShape(20.dp))
            .background(p.surf)
            .clickable(onClick = onClick)
            .heightIn(min = 58.dp)
            .padding(horizontal = 14.dp, vertical = 9.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Box(
            Modifier.size(40.dp).background(p.high, RoundedCornerShape(12.dp)),
            contentAlignment = Alignment.Center,
        ) {
            Ico(R.drawable.ic_archive, p.mute, size = 20.dp)
        }
        Text(
            stringResource(R.string.archived),
            color = p.fg,
            fontSize = 15.5.sp,
            fontWeight = FontWeight.Medium,
            modifier = Modifier.weight(1f),
        )
        Text(count.toString(), color = p.mute, fontSize = 13.sp, maxLines = 1)
        Ico(R.drawable.ic_chevron_right, p.mute, size = 18.dp)
    }
}

/** 「已归档」页：有归档的仓库，最近归档的在前，临时会话在最后；点一个看它的归档。 */
@Composable
fun ArchivesScreen(groups: List<ArchiveGroup>, onBack: () -> Unit, onOpen: (ArchiveGroup) -> Unit) {
    BackHandler(onBack = onBack)
    val p = kuai
    Column(Modifier.fillMaxSize().background(p.bg).statusBarsPadding()) {
        TopBar(stringResource(R.string.archived), onBack)
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState()).wide()) {
            if (groups.isEmpty()) {
                Text(
                    stringResource(R.string.no_archives),
                    color = p.mute,
                    fontSize = 14.5.sp,
                    textAlign = TextAlign.Center,
                    modifier = Modifier.fillMaxWidth().padding(vertical = 64.dp),
                )
            } else {
                Card {
                    groups.forEachIndexed { i, group ->
                        if (i > 0) Line()
                        GroupLine(group) { onOpen(group) }
                    }
                }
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
            Card {
                group.rows.forEachIndexed { i, row ->
                    if (i > 0) Line()
                    ArchivedLine(row) { onRow(row) }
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
            Header(
                row,
                listOf(stringResource(R.string.archived), group.name, host.name).joinToString(" · "),
                onBack,
                if (readable) ({ menu = true }) else null,
                if (row.talkSaved) wants else null,
            ) {
                picked = !wants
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
                LackLines(core, host.id, listOf(runner.key), Modifier.padding(start = 12.dp, end = 12.dp, bottom = 10.dp)) {
                    listOfNotNull(core.runnerLack(host.id, runner.key)).also { lacking = it.isNotEmpty() }
                }
            }
            Box(Modifier.fillMaxWidth().height(1.dp).background(p.line))
            Row(
                Modifier.fillMaxWidth().navigationBarsPadding().padding(start = 16.dp, end = 12.dp, top = 10.dp, bottom = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                val about = listOf(row.reason, stringResource(R.string.ended_at, whenText(row.ended))).filter { it.isNotEmpty() }
                Text(
                    about.joinToString(" · "),
                    color = p.mute,
                    fontSize = 13.sp,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                FootButton(stringResource(R.string.delete_ellipsis), primary = false) { deleting = true }
                if (canContinue && !lacking) {
                    FootButton(stringResource(R.string.continue_label), primary = true) {
                        if (busy) return@FootButton
                        busy = true
                        scope.launch {
                            call { core.continueArchive(host.id, row.id) }.fold({ onOpen(it) }, { error = it.reason(); busy = false })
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

/** 顶栏：返回、程序图标、名称，下面一行「已归档 · 仓库 · 主机」。 */
@Composable
private fun Header(
    row: ArchivedRow,
    sub: String,
    onBack: () -> Unit,
    // 「⋯」：对话读得出的才有
    onMenu: (() -> Unit)?,
    // 存下的画面和对话能切换时：现在显示的是不是对话
    talk: Boolean?,
    onTalk: () -> Unit,
) {
    val p = kuai
    val back = stringResource(R.string.back)
    Row(
        Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(start = 4.dp, end = if (talk == null && onMenu == null) 16.dp else 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Box(
            Modifier.size(48.dp).clip(CircleShape).clickable(onClick = onBack).semantics { contentDescription = back },
            contentAlignment = Alignment.Center,
        ) {
            Ico(R.drawable.ic_arrow_left, p.fg)
        }
        ToolTile(row.tool, null, terminal = row.tool != Tool.Shell, size = 32.dp, radius = 10.dp)
        Column(Modifier.weight(1f)) {
            TitleMark(row.title, 16.sp, row.runner)
            Text(sub, color = p.mute, fontSize = 12.5.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        when (talk) {
            true -> BarButton(R.drawable.ic_terminal, stringResource(R.string.switch_to_terminal), onClick = onTalk)
            false -> BarButton(R.drawable.ic_message_square, stringResource(R.string.switch_to_chat), onClick = onTalk)
            null -> {}
        }
        if (onMenu != null) BarButton(R.drawable.ic_ellipsis_vertical, stringResource(R.string.more), onClick = onMenu)
    }
}

/** 只看的对话底栏里的按钮。 */
@Composable
internal fun FootButton(text: String, primary: Boolean, busy: Boolean = false, onClick: () -> Unit) {
    val p = kuai
    Row(
        Modifier
            .height(44.dp)
            .clip(RoundedCornerShape(14.dp))
            .background(if (primary) p.accFill else p.high)
            .clickable(onClick = onClick)
            .padding(horizontal = 18.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (busy) Spinner(15.dp, color = if (primary) p.onAcc else p.mute)
        Text(text, color = if (primary) p.onAcc else p.fg, fontSize = 15.sp, fontWeight = FontWeight.SemiBold, maxLines = 1)
    }
}

@Composable
private fun Card(content: @Composable () -> Unit) {
    Column(
        Modifier
            .padding(start = 12.dp, end = 12.dp, top = 6.dp)
            .fillMaxWidth()
            .clip(RoundedCornerShape(20.dp))
            .background(kuai.surf),
    ) { content() }
}

/** 行与行之间的线：从文字那一列开始。 */
@Composable
private fun Line() {
    Box(Modifier.fillMaxWidth().padding(start = 66.dp).height(1.dp).background(kuai.line))
}

@Composable
private fun GroupLine(group: ArchiveGroup, onClick: () -> Unit) {
    val p = kuai
    // 图标和颜色照首页各组的标题
    val icon = when (group.kind) {
        GroupKind.SCRATCH -> R.drawable.ic_message_square
        else -> R.drawable.ic_folder
    }
    val tint = when (group.kind) {
        GroupKind.REPO -> p.hues[Math.floorMod(group.key.hashCode(), p.hues.size)]
        else -> p.mute
    }
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 58.dp)
            .clickable(onClick = onClick)
            .padding(horizontal = 14.dp, vertical = 9.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Box(
            Modifier.size(40.dp).background(p.high, RoundedCornerShape(12.dp)),
            contentAlignment = Alignment.Center,
        ) {
            Ico(icon, tint, size = 20.dp)
        }
        Text(
            group.name,
            color = p.fg,
            fontSize = 15.5.sp,
            fontWeight = FontWeight.Medium,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        Text(group.rows.size.toString(), color = p.mute, fontSize = 13.sp, maxLines = 1)
        Ico(R.drawable.ic_chevron_right, p.mute, size = 18.dp)
    }
}

/** 一条归档：程序、名称、结束的时刻，下面一行是归档的原因。 */
@Composable
private fun ArchivedLine(row: ArchivedRow, onClick: () -> Unit) {
    val p = kuai
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 58.dp)
            .clickable(onClick = onClick)
            .padding(horizontal = 14.dp, vertical = 9.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        ToolTile(row.tool, null, terminal = row.tool != Tool.Shell)
        Column(Modifier.weight(1f)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.weight(1f)) { TitleMark(row.title, 15.5.sp, row.runner, FontWeight.Medium) }
                Spacer(Modifier.size(8.dp))
                Text(whenText(row.ended), color = p.mute, fontSize = 12.5.sp, maxLines = 1)
            }
            if (row.reason.isNotEmpty()) {
                Text(row.reason, color = p.mute, fontSize = 13.5.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
    }
}
