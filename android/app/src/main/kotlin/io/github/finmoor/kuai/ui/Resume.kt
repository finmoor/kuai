package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.Kuai
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.OutsideTalk
import io.github.finmoor.kuai.core.TalksListener
import io.github.finmoor.kuai.front.PastPage
import io.github.finmoor.kuai.front.PastRow
import io.github.finmoor.kuai.front.PastScope
import io.github.finmoor.kuai.front.TalkOpen
import io.github.finmoor.kuai.front.Tool
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

// 恢复会话：在对话里输入 /resume（各家的恢复命令）由 Kuai 接着，不发给程序。列什么由核心定（fr_front::past）。

private class PastFeed : TalksListener {
    /** 又读到了、没读成一次加一 */
    val turned = MutableStateFlow(0)

    override fun changed() {
        turned.update { it + 1 }
    }
}

/** 会话 `id`（程序 `program`）里的「恢复会话」，先找 `words`。`live`：连着。 */
@Composable
internal fun ResumeScreen(core: Core, host: String, id: String, program: String, words: String, live: Boolean, onBack: () -> Unit) {
    val app = LocalContext.current.applicationContext as Kuai
    val scope = rememberCoroutineScope()
    val feed = remember { PastFeed() }
    val search = remember { core.pastSearch(host, id, program, words, feed) }
    var field by remember { mutableStateOf(words) }
    var page by remember { mutableStateOf<PastPage?>(null) }
    val list = rememberLazyListState()
    DisposableEffect(search) {
        onDispose {
            search.hide()
            search.close()
        }
    }
    LaunchedEffect(live) {
        if (!live) return@LaunchedEffect
        call { if (page?.failed?.isNotEmpty() == true) search.again() }
        call { search.show() }
    }
    val turned by feed.turned.collectAsState()
    val sessions by app.board.sessions.collectAsState()
    val archives by app.board.archives.collectAsState()
    LaunchedEffect(turned, live, sessions[host], archives[host]) { call { search.page(zoneMinutes()) }.onSuccess { page = it } }
    val now = page
    LaunchedEffect(list, now) {
        if (now?.more != true) return@LaunchedEffect
        snapshotFlow { list.nearEnd() }.collect { if (it) search.more(now.rows.size.toUInt()) }
    }
    // 换了字、范围：手上的先照新的挑，不够的接着读
    val find = { text: String, where: PastScope -> if (search.set(text, where)) feed.changed() }
    // 点开看的那个；它在列表里的那一行（开着、归档了跟着变）
    var seen by remember { mutableStateOf<Pair<PastRow, OutsideTalk>?>(null) }
    seen?.let { (row, talk) ->
        PastScreen(core, host, now?.rows?.firstOrNull { it.key == row.key } ?: row, talk, live, onDone = onBack) { seen = null }
        return
    }
    BackHandler(onBack = onBack)
    val keyboard = LocalSoftwareKeyboardController.current
    Page(
        head = {
            Column {
                TopBar(stringResource(R.string.resume_session), onBack, close = true)
                Column(Modifier.wide()) {
                    val scopes = now?.scopes.orEmpty()
                    if (scopes.isNotEmpty() && !headerHidden()) {
                        Levels(scopes.map { it.scope.name to it.name }, scopes.firstOrNull { it.on }?.scope?.name ?: "") { picked ->
                            scopes.firstOrNull { it.scope.name == picked }?.let { find(field, it.scope) }
                            scope.launch { list.scrollToItem(0) }
                        }
                    }
                    if (!live) Notice(0, stringResource(R.string.term_connecting), spin = true)
                    if (!now?.failed.isNullOrEmpty()) {
                        Notice(R.drawable.ic_triangle_alert, now.failed) {
                            TextLink(stringResource(R.string.retry), enabled = live) {
                                search.again()
                                feed.changed()
                            }
                        }
                    }
                }
            }
        },
        foot = {
            SearchField(field, stringResource(R.string.resume_search), modifier = Modifier.wide(), glass = true, onDone = { keyboard?.hide() }) {
                field = it
                find(it, search.scope())
                scope.launch { list.scrollToItem(0) }
            }
        },
    ) { pad ->
        BoxWithConstraints(Modifier.fillMaxSize()) {
            LazyColumn(Modifier.fillMaxSize(), list, pad.wideIn(maxWidth)) {
                val rows = now?.rows.orEmpty()
                itemsIndexed(rows, key = { _, row -> row.key }) { at, row ->
                    Column {
                        if (row.day.isNotEmpty()) SectionLabel(row.day, first = at == 0)
                        PastLine(row) {
                            scope.launch { call { search.outside(row.key) }.getOrNull()?.let { seen = row to it } }
                        }
                    }
                }
                val end = now?.end.orEmpty()
                if (end.isNotEmpty()) item(key = "~end") {
                    if (rows.isEmpty() && now?.busy == false) return@item Blank(R.drawable.ic_search, end)
                    Row(
                        Modifier.fillMaxWidth().padding(horizontal = EDGE, vertical = if (rows.isEmpty()) 62.dp else 18.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(10.dp, Alignment.CenterHorizontally),
                    ) {
                        Sticks(20.dp)
                        Text(end, color = kuai.mute, fontSize = 15.sp)
                    }
                }
            }
        }
    }
}

/** 一个以前的会话：标题，下面是分支、目录（不在这个会话的目录里的）、时间，右边是「已打开」「已归档」。 */
@Composable
private fun PastLine(row: PastRow, onClick: () -> Unit) {
    val said = listOf(row.branch, if (row.away) row.dir else "", clockText(row.updated)).filter { it.isNotEmpty() }
    RowItem(row.title, sub = said.joinToString(" · "), onClick = onClick) { Tail(row.tag) }
}

/** 时刻写短：今天、昨天的写时分（上面写着是哪天），更早的写日期。 */
private fun clockText(secs: ULong): String {
    val at = Instant.ofEpochSecond(secs.toLong()).atZone(ZoneId.systemDefault())
    val today = LocalDate.now()
    val day = at.toLocalDate()
    return at.format(DateTimeFormatter.ofPattern(if (day >= today.minusDays(1)) "HH:mm" else if (day.year == today.year) "MM-dd" else "yyyy-MM-dd"))
}

/** 以前的一个会话：停在末尾，底下「恢复」。开着的切过去，归档的、任务的运行、别处开的照各自的办法打开，现在这个会话不动。 */
@Composable
private fun PastScreen(core: Core, host: String, row: PastRow, talk: OutsideTalk, live: Boolean, onDone: () -> Unit, onBack: () -> Unit) {
    BackHandler(onBack = onBack)
    val go = LocalGo.current
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(live) { error = null }
    val open = {
        when (val to = row.open) {
            is TalkOpen.Session -> {
                onDone()
                go?.session(to.id)
            }
            is TalkOpen.Run -> {
                onDone()
                go?.run(to.task, to.id)
            }
            is TalkOpen.Archive, TalkOpen.Outside -> {
                busy = true
                error = null
                scope.launch {
                    call { if (to is TalkOpen.Archive) core.continueArchive(host, to.id) else core.continueOutside(host, talk.talk) }
                        .fold({
                            onDone()
                            go?.session(it)
                        }, { error = it.reason() })
                    busy = false
                }
            }
        }
        Unit
    }
    val can = row.open != TalkOpen.Outside || talk.canContinue
    LinkHost(rememberFileNav(core, host, LocalFileNav.current?.hostName.orEmpty(), "dir:" + talk.cwd)) {
        CompositionLocalProvider(LocalChatFind provides null, LocalDetails provides null) {
            ChatBody(
                core,
                host,
                talk.talk,
                tool = null,
                outside = talk.talk,
                head = {
                    val sub = listOf(row.branch, row.dir).filter { it.isNotEmpty() }.joinToString(" · ")
                    TopBar(row.title, onBack, sub = sub, lead = { ToolIco(Tool.Program(talk.agent), 20.dp) })
                },
                foot = {
                    val note = listOf(row.tag, whenText(row.updated), if (can) "" else stringResource(R.string.no_continue)).filter { it.isNotEmpty() }
                    FootColumn(note.joinToString(" · "), error) {
                        if (can) Btn(stringResource(R.string.resume), kind = Kind.MAIN, wide = true, enabled = live, busy = busy, onClick = open)
                    }
                },
            )
        }
    }
}
