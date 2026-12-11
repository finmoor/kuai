package io.github.finmoor.kuai.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.HostStatus
import io.github.finmoor.kuai.core.HostView

/** 切换主机：各台的状态、别的主机上有几个待查看。 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun HostSheet(
    hosts: List<HostView>,
    current: String?,
    onPick: (String) -> Unit,
    onAdd: () -> Unit,
    onInfo: (String) -> Unit,
    onDismiss: () -> Unit,
) {
    val p = kuai
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = p.raised,
        scrimColor = p.scrim,
        shape = RoundedCornerShape(topStart = 24.dp, topEnd = 24.dp),
        dragHandle = {
            Box(
                Modifier
                    .padding(top = 10.dp, bottom = 2.dp)
                    .width(36.dp)
                    .height(4.dp)
                    .background(p.line, RoundedCornerShape(2.dp)),
            )
        },
    ) {
        Column(Modifier.navigationBarsPadding().padding(bottom = 12.dp)) {
            Text(
                stringResource(R.string.hosts),
                color = p.fg,
                fontSize = 18.sp,
                fontWeight = FontWeight.SemiBold,
                modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 10.dp, bottom = 6.dp),
            )
            hosts.forEach { host -> HostLine(host, host.id == current, onInfo = { onInfo(host.id) }) { onPick(host.id) } }
            Row(
                Modifier
                    .fillMaxWidth()
                    .heightIn(min = 56.dp)
                    .clickable(onClick = onAdd)
                    .padding(start = 14.dp, end = 16.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Box(Modifier.size(34.dp), contentAlignment = Alignment.Center) {
                    Ico(R.drawable.ic_scan_line, p.accText, size = 20.dp)
                }
                Text(stringResource(R.string.add_host), color = p.accText, fontSize = 16.sp)
            }
        }
    }
}

@Composable
private fun HostLine(host: HostView, on: Boolean, onInfo: () -> Unit, onClick: () -> Unit) {
    val p = kuai
    val status = host.status
    val (dot, words, bad) = when (status) {
        is HostStatus.Connected -> Triple(p.green, stringResource(R.string.host_connected), false)
        is HostStatus.Failed -> Triple(p.red, stringResource(R.string.host_unreachable), true)
        is HostStatus.KeyChanged -> Triple(p.red, stringResource(R.string.host_key_changed), true)
        is HostStatus.Disabled -> Triple(p.dim, stringResource(R.string.host_disabled), false)
        is HostStatus.Connecting -> Triple(p.dim, stringResource(R.string.host_connecting), false)
    }
    val waiting = stringResource(R.string.waiting_count, host.waiting.toInt())
    val sub = buildAnnotatedString {
        withStyle(SpanStyle(color = if (bad) p.red else p.mute)) { append(words) }
        if (host.waiting > 0u && !on && status is HostStatus.Connected) {
            withStyle(SpanStyle(color = p.mute)) { append(" · ") }
            withStyle(SpanStyle(color = p.waitText)) { append(waiting) }
        }
    }
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 62.dp)
            .background(if (on) p.sel else p.raised)
            .clickable(onClick = onClick)
            .padding(start = 14.dp, end = 4.dp, top = 8.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Box(Modifier.size(34.dp)) {
            Box(
                Modifier.size(34.dp).background(p.high, RoundedCornerShape(10.dp)),
                contentAlignment = Alignment.Center,
            ) {
                Ico(R.drawable.ic_server, p.mute, size = 20.dp)
            }
            Box(
                Modifier
                    .align(Alignment.BottomEnd)
                    .offset(3.dp, 3.dp)
                    .size(11.dp)
                    .background(dot, CircleShape)
                    .border(2.dp, if (on) p.sel else p.raised, CircleShape),
            )
        }
        Column(Modifier.weight(1f)) {
            Text(host.name, color = p.fg, fontSize = 16.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(sub, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        if (on) Ico(R.drawable.ic_check, p.accText, size = 20.dp)
        val info = stringResource(R.string.host_info)
        Box(
            Modifier.size(44.dp).clip(CircleShape).clickable(onClick = onInfo).semantics { contentDescription = info },
            contentAlignment = Alignment.Center,
        ) {
            Ico(R.drawable.ic_info, p.mute, size = 20.dp)
        }
    }
}
