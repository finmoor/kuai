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
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.HostView
import io.github.finmoor.kuai.core.SessionGroup
import io.github.finmoor.kuai.core.SessionRow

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
    onBack: () -> Unit,
) {
    BackHandler(onBack = onBack)
    val last = remember(host.id, id) { Last() }
    groups?.firstNotNullOfOrNull { g -> g.sessions.firstOrNull { it.id == id }?.let { Found(g, it) } }?.let { last.found = it }
    val found = last.found
    var menu by remember { mutableStateOf(false) }
    Column(Modifier.fillMaxSize().background(kuai.bg).statusBarsPadding()) {
        Header(found, host.name, onBack) { menu = true }
        // 对话会话的编号以 a 开头（终端是 t），列表还没到时也分得出
        if (found?.row?.chat ?: id.startsWith("a")) ChatBody(core, host.id, id, found?.row?.tool) else TerminalBody(core, host.id, id)
    }
    if (menu) {
        SessionMenu(
            core,
            host.id,
            id,
            found?.row?.title ?: "",
            onDismiss = { menu = false },
            onChanges = { dir ->
                menu = false
                onChanges(dir, found?.group?.name ?: dir.trimEnd('/', '\\').substringAfterLast('/').substringAfterLast('\\'))
            },
        ) {
            menu = false
            onBack()
        }
    }
}

/** 顶栏。横屏时矮一些、名字和「仓库 · 主机」排在一行，输入法弹出着时收起。 */
@Composable
private fun Header(found: Found?, hostName: String, onBack: () -> Unit, onMenu: () -> Unit) {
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
        val more = stringResource(R.string.more)
        Box(
            Modifier.size(44.dp).clip(CircleShape).clickable(onClick = onMenu).semantics { contentDescription = more },
            contentAlignment = Alignment.Center,
        ) {
            Ico(R.drawable.ic_ellipsis_vertical, p.fg, size = 22.dp)
        }
    }
}
