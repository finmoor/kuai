package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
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
import io.github.finmoor.kuai.core.ArchiveGroup
import io.github.finmoor.kuai.core.ArchivedRow
import io.github.finmoor.kuai.core.GroupKind
import io.github.finmoor.kuai.core.Tool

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
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState())) {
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

/** 一个仓库（目录、临时会话）的归档，新的在前；点一条出底部的菜单（继续、删除）。 */
@Composable
fun ArchiveGroupScreen(group: ArchiveGroup, onBack: () -> Unit, onRow: (ArchivedRow) -> Unit) {
    BackHandler(onBack = onBack)
    val p = kuai
    Column(Modifier.fillMaxSize().background(p.bg).statusBarsPadding()) {
        TopBar(group.name, onBack)
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState())) {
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
        ToolTile(row.tool, null, terminal = !row.chat && row.tool != Tool.SHELL)
        Column(Modifier.weight(1f)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    row.title,
                    color = p.fg,
                    fontSize = 15.5.sp,
                    fontWeight = FontWeight.Medium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                Spacer(Modifier.size(8.dp))
                Text(whenText(row.ended), color = p.mute, fontSize = 12.5.sp, maxLines = 1)
            }
            if (row.reason.isNotEmpty()) {
                Text(row.reason, color = p.mute, fontSize = 13.5.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
    }
}
