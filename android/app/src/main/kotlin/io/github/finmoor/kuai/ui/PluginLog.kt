package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.LogHandle
import io.github.finmoor.kuai.core.LogListener
import io.github.finmoor.kuai.core.LogRow
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/** 开着的时候最多留几条，多了去掉最早的。 */
private const val LOG_MOST = 5000

private class LogFeed : LogListener {
    /** 还没来第一块的是空的 */
    val rows = MutableStateFlow<List<LogRow>?>(null)
    val error = MutableStateFlow<String?>(null)

    override fun lines(fresh: List<LogRow>, first: Boolean) {
        error.value = null
        rows.update { if (first) fresh else (it.orEmpty() + fresh).takeLast(LOG_MOST) }
    }

    override fun failed(error: String) {
        this.error.value = error
    }
}

/**
 * 一个插件的日志：收发的消息、标准错误输出。停在最底下时跟着新的走；长按一条复制，长的点「共 N KB」看后面的。
 */
@Composable
internal fun PluginLogScreen(core: Core, host: String, name: String, live: Boolean, onBack: () -> Unit) {
    BackHandler(onBack = onBack)
    val p = kuai
    val clipboard = LocalClipboard.current
    val haptics = LocalHapticFeedback.current
    val scope = rememberCoroutineScope()
    val feed = remember(host, name) { LogFeed() }
    val rows by feed.rows.collectAsState()
    val failed by feed.error.collectAsState()
    // 点开过的那几条
    val whole = remember(host, name) { mutableStateMapOf<ULong, String>() }
    var handle by remember { mutableStateOf<LogHandle?>(null) }
    val owner = LocalLifecycleOwner.current
    LaunchedEffect(host, name, live) {
        if (!live) return@LaunchedEffect
        // 切到后台放下，回来重新打开
        owner.lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            val open = call { core.openPluginLog(host, name, zoneMinutes(), feed) }.onFailure { feed.error.value = it.reason() }.getOrNull() ?: return@repeatOnLifecycle
            handle = open
            try {
                awaitCancellation()
            } finally {
                handle = null
                open.close()
            }
        }
    }
    val list = rememberLazyListState()
    var follow by remember { mutableStateOf(true) }
    LaunchedEffect(list) { snapshotFlow { list.isScrollInProgress }.collect { if (!it) follow = !list.canScrollForward } }
    LaunchedEffect(rows?.lastOrNull()?.seq) { if (follow) rows?.lastIndex?.let { if (it > 0) list.scrollToItem(it) } }

    Column(Modifier.fillMaxSize().background(p.bg).statusBarsPadding().navigationBarsPadding()) {
        TitleBar(stringResource(R.string.log), name, onBack) {
            val all = rows
            if (!all.isNullOrEmpty()) {
                BarButton(R.drawable.ic_copy, stringResource(R.string.copy_all)) {
                    copyText(clipboard, scope, all.joinToString("\n") { "${it.at} ${it.mark} ${it.text}" })
                }
            }
        }
        failed?.let { Strip(R.drawable.ic_triangle_alert, stringResource(R.string.read_failed, it)) }
        if (!live) Strip(null, stringResource(R.string.host_not_connected))
        val now = rows
        when {
            now == null -> if (failed == null && live) Waiting(stringResource(R.string.reading))
            now.isEmpty() -> Text(
                stringResource(R.string.log_none),
                color = p.mute,
                fontSize = 14.5.sp,
                lineHeight = 21.sp,
                modifier = Modifier.padding(horizontal = 20.dp, vertical = 16.dp),
            )
            else -> LazyColumn(Modifier.fillMaxSize(), list, contentPadding = PaddingValues(vertical = 8.dp)) {
                items(now, key = { it.seq.toLong() }) { row ->
                    LogLine(
                        row,
                        whole[row.seq],
                        onMore = {
                            scope.launch { handle?.let { open -> call { open.whole(row.seq, false) }.getOrNull() }?.let { whole[row.seq] = it } }
                        },
                        onCopy = {
                            haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                            scope.launch {
                                val full = if (row.more.isEmpty()) null else handle?.let { open -> call { open.whole(row.seq, true) }.getOrNull() }
                                copyText(clipboard, scope, full ?: row.text)
                            }
                        },
                    )
                }
            }
        }
    }
}

@Composable
private fun LogLine(row: LogRow, whole: String?, onMore: () -> Unit, onCopy: () -> Unit) {
    val p = kuai
    val quiet = row.tone == "kuai"
    val color = when (row.tone) {
        "sent" -> p.accText
        "received" -> p.green
        "stderr" -> p.red
        else -> p.mute
    }
    Row(
        Modifier
            .fillMaxWidth()
            .combinedClickable(onLongClickLabel = stringResource(R.string.copy), onLongClick = onCopy, onClick = {})
            .padding(horizontal = 14.dp, vertical = 3.dp),
        horizontalArrangement = Arrangement.spacedBy(7.dp),
    ) {
        Text(row.at, color = p.dim, fontSize = 11.5.sp, lineHeight = 18.sp, fontFamily = FontFamily.Monospace)
        Text(
            row.mark,
            color = color,
            fontSize = 12.sp,
            lineHeight = 18.sp,
            fontFamily = FontFamily.Monospace,
            modifier = Modifier.widthIn(min = 10.dp).semantics { contentDescription = row.label },
        )
        Column(Modifier.weight(1f)) {
            Text(whole ?: row.text, color = if (quiet) p.mute else p.fg, fontSize = 12.sp, lineHeight = 18.sp, fontFamily = FontFamily.Monospace)
            if (row.more.isNotEmpty()) {
                // 点开过了：剩下的靠复制
                Box(
                    Modifier
                        .clip(RoundedCornerShape(6.dp))
                        .then(if (whole == null) Modifier.clickable(onClick = onMore) else Modifier)
                        .padding(vertical = 5.dp),
                ) { Text(row.more, color = if (whole == null) p.accText else p.dim, fontSize = 12.sp) }
            }
        }
    }
}
