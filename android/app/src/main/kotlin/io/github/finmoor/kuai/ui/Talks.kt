package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.Kuai
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.HostStatus
import io.github.finmoor.kuai.core.HostView
import io.github.finmoor.kuai.core.OutsideTalk
import io.github.finmoor.kuai.core.TalksListener
import io.github.finmoor.kuai.front.TalkCard
import io.github.finmoor.kuai.front.TalkHit
import io.github.finmoor.kuai.front.TalkOpen
import io.github.finmoor.kuai.front.TalkPage
import io.github.finmoor.kuai.front.TalkProgram
import io.github.finmoor.kuai.front.Tool
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

// 搜索对话：在这台主机的全部对话里找，归档了的、不是在 Kuai 里开的都在内。搜到哪、画什么由核心定（fr_front::talks）。

/** 一个对话先列几处（同 `fr_front::talks::SHOWN`） */
private const val SHOWN = 3

/** 一台主机上搜着的：看完一个对话回来还是原样（搜的字、展开的、滚到哪）。 */
class TalkBook(core: Core, val host: String) : TalksListener {
    val search = core.talkSearch(host, this)

    /** 又搜到了、没搜成一次加一 */
    val turned = MutableStateFlow(0)
    var page by mutableStateOf<TalkPage?>(null)

    /** 全部列出来的卡片 */
    val unfolded = mutableStateListOf<String>()
    var at = 0 to 0

    override fun changed() {
        turned.update { it + 1 }
    }

    /** 搜 `word`，只搜程序 `program`；换了的从头列。 */
    fun find(word: String, program: String) {
        if (!search.find(word, program)) return
        unfolded.clear()
        at = 0 to 0
        changed()
    }
}

/** 「搜索对话」页。`onOpen`：点开一处，去它现在在的地方；外部对话的另给打开要用的。 */
@Composable
fun TalksScreen(host: HostView, book: TalkBook, onBack: () -> Unit, onOpen: (Found, TalkOpen, OutsideTalk?) -> Unit) {
    BackHandler(onBack = onBack)
    val p = kuai
    val app = LocalContext.current.applicationContext as Kuai
    val scope = rememberCoroutineScope()
    val connected = host.status is HostStatus.Connected
    // 系统结束过 App 再回来：照原来的字重新搜
    var field by rememberSaveable(stateSaver = TextFieldValue.Saver) {
        mutableStateOf(book.search.query().let { TextFieldValue(it, TextRange(it.length)) })
    }
    var program by rememberSaveable { mutableStateOf(book.search.program()) }
    // 点了搜不了的程序：写原因
    var blocked by remember { mutableStateOf("") }
    val list = rememberLazyListState(book.at.first, book.at.second)
    DisposableEffect(book) {
        onDispose {
            book.at = list.firstVisibleItemIndex to list.firstVisibleItemScrollOffset
            book.search.hide()
        }
    }
    // 连上了、重新连上：没搜成的从头再搜，别的接着
    LaunchedEffect(book, connected) {
        if (!connected) return@LaunchedEffect
        call { if (book.page?.failed?.isNotEmpty() == true) book.search.again() }
        call { book.search.show() }
    }
    val word = field.text.trim()
    LaunchedEffect(book, word, program, field.composition != null) {
        // 停一下再搜；输入法还组着字的多等一会儿
        if (word != book.search.query()) delay(if (field.composition != null) 600 else 250)
        if (word == book.search.query() && program == book.search.program()) return@LaunchedEffect
        call { book.find(word, program) }
        list.scrollToItem(0)
    }
    // 会话、归档、任务的运行、插件变了，它现在在哪、标着什么也跟着变
    val turned by book.turned.collectAsState()
    val sessions by app.board.sessions.collectAsState()
    val archives by app.board.archives.collectAsState()
    val tasks by app.board.tasks.collectAsState()
    val places by app.board.places.collectAsState()
    LaunchedEffect(book, turned, connected, sessions[host.id], archives[host.id], tasks[host.id], places[host.id]) {
        call { book.search.page() }.onSuccess { book.page = it }
    }
    val page = book.page
    // 列表不满、快到底了：再要一些
    LaunchedEffect(list, page) {
        if (page?.more != true) return@LaunchedEffect
        snapshotFlow { list.nearEnd() }.collect { if (it) book.search.more(page.cards.size.toUInt()) }
    }
    val open = { card: TalkCard, item: String ->
        val found = { id: String -> Found(id, book.search.query(), item) }
        when (val now = card.open) {
            is TalkOpen.Session -> onOpen(found(now.id), now, null)
            is TalkOpen.Archive -> onOpen(found(now.id), now, null)
            is TalkOpen.Run -> onOpen(found("run:" + now.id), now, null)
            TalkOpen.Outside -> {
                scope.launch {
                    call { book.search.outside(card.key) }.getOrNull()?.let { onOpen(found(it.talk), now, it) }
                }
                Unit
            }
        }
    }
    val focus = remember { FocusRequester() }
    val keyboard = LocalSoftwareKeyboardController.current
    // 空着才弹键盘：看完一个对话回来的不挡着列表
    LaunchedEffect(Unit) { if (field.text.isEmpty()) focus.requestFocus() }
    Page(
        head = {
            Column {
                TopBar(stringResource(R.string.search), onBack, close = true)
                val programs = page?.programs.orEmpty()
                if (programs.isNotEmpty()) {
                    Programs(programs, program) {
                        blocked = it.blocked
                        if (it.blocked.isEmpty()) program = it.id
                    }
                }
                if (!connected) Strip(null, stringResource(R.string.connecting_to, host.name), spin = true)
                if (blocked.isNotEmpty()) Strip(R.drawable.ic_info, blocked)
                page?.failed.orEmpty().forEachIndexed { nth, line ->
                    Strip(R.drawable.ic_triangle_alert, line, action = if (nth == 0) stringResource(R.string.retry) else null) {
                        scope.launch { call { book.search.again() } }
                        book.changed()
                    }
                }
            }
        },
        foot = {
            SearchField(
                field.text,
                stringResource(R.string.search_chat_content),
                modifier = Modifier.wide(),
                glass = true,
                focus = focus,
                onDone = { keyboard?.hide() },
            ) { field = TextFieldValue(it, TextRange(it.length)) }
        },
    ) { pad ->
        BoxWithConstraints(Modifier.fillMaxSize()) {
            val side = sideOf(maxWidth)
            LazyColumn(Modifier.fillMaxSize(), list, PaddingValues(side, pad.calculateTopPadding(), side, pad.calculateBottomPadding())) {
                items(page?.cards.orEmpty(), key = { it.key }) { card ->
                    val whole = card.key in book.unfolded
                    val hits = if (whole) card.hits else card.hits.take(SHOWN)
                    TalkFound(card, hits, onOpen = { open(card, it) }) {
                        // 列出来的都列了：到对话里接着找
                        if (whole || card.hits.size <= SHOWN) open(card, card.hits.last().item) else book.unfolded.add(card.key)
                    }
                }
                if (!page?.end.isNullOrEmpty()) item(key = "~end") { End(page) }
            }
        }
    }
}

private fun LazyListState.nearEnd(): Boolean {
    val info = layoutInfo
    val last = info.visibleItemsInfo.lastOrNull() ?: return false
    return last.index >= info.totalItemsCount - 3
}

/** 选只搜哪个程序；搜不了的灰着，点了写原因。 */
@Composable
private fun Programs(programs: List<TalkProgram>, picked: String, onPick: (TalkProgram) -> Unit) {
    val p = kuai
    Row(
        Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 18.dp),
        horizontalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        programs.forEach { one ->
            Tag(
                one.name,
                one.id == picked,
                Modifier.alpha(if (one.blocked.isEmpty()) 1f else 0.5f),
                trail = if (one.id.isEmpty()) null else ({ Ico(toolIcon(Tool.Program(one.id)), p.mute, size = 15.dp) }),
            ) { onPick(one) }
        }
    }
}

/** 一个对话：标题、在哪、什么时候，下面各处命中的字。 */
@Composable
private fun TalkFound(card: TalkCard, hits: List<TalkHit>, onOpen: (String) -> Unit, onMore: () -> Unit) {
    val p = kuai
    val more = card.hits.size - hits.size + card.more.toInt()
    Column(Modifier.padding(bottom = 10.dp)) {
        RowItem(
            card.title,
            sub = listOf(card.tag, card.place, whenText(card.updated)).filter { it.isNotEmpty() }.joinToString(" · "),
            beside = card.runner?.let { { Box(Modifier.padding(start = 8.dp)) { RunnerIcon(it, p.dim, 15.dp) } } },
            onClick = { card.hits.firstOrNull()?.let { onOpen(it.item) } },
        ) { Glyph(toolIcon(Tool.Program(card.key.substringBefore('/')))) }
        hits.forEach { hit ->
            val text = remember(hit) {
                buildAnnotatedString {
                    hit.parts.forEach { part -> if (part.hit) withStyle(SpanStyle(background = p.findBack)) { append(part.text) } else append(part.text) }
                }
            }
            Text(
                text,
                color = p.mute,
                fontSize = 14.5.sp,
                lineHeight = 22.sp,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.fillMaxWidth().rowTap { onOpen(hit.item) }.padding(horizontal = EDGE, vertical = 6.dp),
            )
        }
        if (more > 0) Box(Modifier.padding(start = EDGE - 10.dp)) { TextLink(pluralStringResource(R.plurals.more_hits, more, more), onClick = onMore) }
    }
}

/** 列表末尾：正在搜、没有匹配的。 */
@Composable
private fun End(page: TalkPage) {
    if (page.cards.isEmpty() && !page.busy) return Blank(R.drawable.ic_search, page.end)
    Row(
        Modifier.fillMaxWidth().padding(horizontal = EDGE, vertical = if (page.cards.isEmpty()) 62.dp else 18.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp, Alignment.CenterHorizontally),
    ) {
        if (page.busy) Sticks(20.dp)
        Text(page.end, color = kuai.mute, fontSize = 15.sp, textAlign = TextAlign.Center)
    }
}

// ---------- 外部对话 ----------

internal val OutsideSaver = listSaver<OutsideTalk?, String>(
    save = { one -> one?.let { listOf(it.talk, it.title, it.agent, it.program, it.dir, it.cwd, it.updated.toString(), it.canContinue.toString()) } ?: emptyList() },
    restore = { it.takeIf { kept -> kept.size == 8 }?.let { kept -> OutsideTalk(kept[0], kept[1], kept[2], kept[3], kept[4], kept[5], kept[6].toULong(), kept[7] == "true") } },
)

/** 一个不是在 Kuai 里开的对话：只看，能接着它开一个会话（`onStarted`）。 */
@Composable
fun OutsideScreen(core: Core, host: HostView, talk: OutsideTalk, found: Found?, onBack: () -> Unit, onStarted: (String) -> Unit) {
    BackHandler(onBack = onBack)
    val p = kuai
    val scope = rememberCoroutineScope()
    var busy by remember(talk) { mutableStateOf(false) }
    var error by remember(talk) { mutableStateOf<String?>(null) }
    // 重新连上了：上一回的原因不再写着
    LaunchedEffect(host.status is HostStatus.Connected) { error = null }
    val find = remember(talk, found) { ChatFind(found) }
    LinkHost(rememberFileNav(core, host, "dir:" + talk.cwd)) {
        Column(Modifier.fillMaxSize().background(p.bg).statusBarsPadding()) {
            val sub = listOf(stringResource(R.string.outside_chat), talk.program, talk.dir).joinToString(" · ")
            TopBar(talk.title, onBack, sub = sub, lead = { Ico(toolIcon(Tool.Program(talk.agent)), p.mute, 20.dp) }) {
                if (find.ready) BarButton(R.drawable.ic_search, stringResource(R.string.find_in_chat)) { find.show() }
            }
            // 底栏让开了导航条：里面的对话不再让
            Box(Modifier.weight(1f).fillMaxWidth().consumeWindowInsets(WindowInsets.navigationBars)) {
                CompositionLocalProvider(LocalChatFind provides find) {
                    ChatBody(core, host.id, talk.talk, tool = null, outside = talk.talk)
                }
            }
            error?.let { Strip(R.drawable.ic_triangle_alert, it) }
            Row(
                Modifier.navigationBarsPadding().wide().fillMaxWidth().padding(start = EDGE, end = 20.dp, top = 8.dp, bottom = 16.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Text(
                    if (talk.canContinue) whenText(talk.updated) else stringResource(R.string.no_continue),
                    color = p.mute,
                    fontSize = 14.sp,
                    lineHeight = 20.sp,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                if (talk.canContinue) {
                    Btn(stringResource(R.string.continue_chat), kind = Kind.MAIN, busy = busy) {
                        busy = true
                        error = null
                        scope.launch {
                            call { core.continueOutside(host.id, talk.talk) }.fold(onStarted) { error = it.reason() }
                            busy = false
                        }
                    }
                }
            }
        }
    }
}
