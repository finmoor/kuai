package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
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
    Column(Modifier.fillMaxSize().background(p.bg).statusBarsPadding()) {
        TalkBar(field, onBack) { field = it }
        if (!connected) Strip(null, stringResource(R.string.connecting_to, host.name), spin = true)
        val programs = page?.programs.orEmpty()
        if (programs.isNotEmpty()) {
            Programs(programs, program) {
                blocked = it.blocked
                if (it.blocked.isEmpty()) program = it.id
            }
        }
        if (blocked.isNotEmpty()) Strip(R.drawable.ic_info, blocked)
        page?.failed.orEmpty().forEachIndexed { nth, line ->
            Strip(R.drawable.ic_triangle_alert, line, action = if (nth == 0) stringResource(R.string.retry) else null) {
                scope.launch { call { book.search.again() } }
                book.changed()
            }
        }
        BoxWithConstraints(Modifier.weight(1f).fillMaxWidth()) {
            val side = sideOf(maxWidth)
            val bottom = WindowInsets.navigationBars.union(WindowInsets.ime).asPaddingValues().calculateBottomPadding()
            LazyColumn(
                state = list,
                modifier = Modifier.fillMaxSize(),
                contentPadding = PaddingValues(start = 12.dp + side, end = 12.dp + side, bottom = 20.dp + bottom),
            ) {
                items(page?.cards.orEmpty(), key = { it.key }) { card ->
                    val whole = card.key in book.unfolded
                    val hits = if (whole) card.hits else card.hits.take(SHOWN)
                    Card(card, hits, onOpen = { open(card, it) }) {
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

/** 顶栏：返回、搜索框。 */
@Composable
private fun TalkBar(field: TextFieldValue, onBack: () -> Unit, onChange: (TextFieldValue) -> Unit) {
    val p = kuai
    val back = stringResource(R.string.back)
    val clear = stringResource(R.string.clear)
    val focus = remember { FocusRequester() }
    val keyboard = LocalSoftwareKeyboardController.current
    // 空着才弹键盘：看完一个对话回来的不挡着列表
    LaunchedEffect(Unit) { if (field.text.isEmpty()) focus.requestFocus() }
    Row(
        Modifier.fillMaxWidth().padding(start = 4.dp, end = 12.dp, top = 6.dp, bottom = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Box(
            Modifier.size(48.dp).clip(CircleShape).clickable(onClick = onBack).semantics { contentDescription = back },
            contentAlignment = Alignment.Center,
        ) {
            Ico(R.drawable.ic_arrow_left, p.fg)
        }
        BasicTextField(
            value = field,
            onValueChange = onChange,
            singleLine = true,
            textStyle = TextStyle(color = p.fg, fontSize = 15.sp),
            cursorBrush = SolidColor(p.accText),
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
            keyboardActions = KeyboardActions(onSearch = { keyboard?.hide() }),
            modifier = Modifier.weight(1f).focusRequester(focus),
            decorationBox = { inner ->
                Row(
                    Modifier
                        .fillMaxWidth()
                        .heightIn(min = 44.dp)
                        .background(p.surf, RoundedCornerShape(14.dp))
                        .border(1.dp, p.line, RoundedCornerShape(14.dp))
                        .padding(start = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Ico(R.drawable.ic_search, p.mute, size = 18.dp)
                    Box(Modifier.weight(1f)) {
                        if (field.text.isEmpty()) Text(stringResource(R.string.search_chat_content), color = p.mute, fontSize = 15.sp, maxLines = 1)
                        inner()
                    }
                    if (field.text.isEmpty()) {
                        Spacer(Modifier.size(4.dp))
                    } else {
                        Box(
                            Modifier
                                .size(42.dp)
                                .clip(CircleShape)
                                .clickable {
                                    onChange(TextFieldValue())
                                    focus.requestFocus()
                                }
                                .semantics { contentDescription = clear },
                            contentAlignment = Alignment.Center,
                        ) { Ico(R.drawable.ic_x, p.mute, size = 18.dp) }
                    }
                }
            },
        )
    }
}

/** 选只搜哪个程序；搜不了的灰着，点了写原因。 */
@Composable
private fun Programs(programs: List<TalkProgram>, picked: String, onPick: (TalkProgram) -> Unit) {
    val p = kuai
    Row(
        Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(start = 12.dp, end = 12.dp, top = 2.dp, bottom = 8.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        programs.forEach { one ->
            val on = one.id == picked
            val color = when {
                one.blocked.isNotEmpty() -> p.dim
                on -> p.accText
                else -> p.fg
            }
            Row(
                Modifier
                    .heightIn(min = 34.dp)
                    .clip(RoundedCornerShape(17.dp))
                    .background(if (on) p.tonal else p.surf)
                    .clickable { onPick(one) }
                    .padding(horizontal = 12.dp, vertical = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                if (one.id.isNotEmpty()) Ico(toolIcon(Tool.Program(one.id)), color, size = 15.dp)
                Text(one.name, color = color, fontSize = 13.5.sp, maxLines = 1)
            }
        }
    }
}

/** 一个对话：程序、标题、在哪、什么时候，下面各处命中的字。 */
@Composable
private fun Card(card: TalkCard, hits: List<TalkHit>, onOpen: (String) -> Unit, onMore: () -> Unit) {
    val p = kuai
    val more = card.hits.size - hits.size + card.more.toInt()
    Column(Modifier.padding(top = 10.dp).fillMaxWidth().clip(RoundedCornerShape(20.dp)).background(p.surf)) {
        Row(
            Modifier
                .fillMaxWidth()
                .clickable { card.hits.firstOrNull()?.let { onOpen(it.item) } }
                .padding(start = 14.dp, end = 14.dp, top = 11.dp, bottom = 9.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            ToolTile(Tool.Program(card.key.substringBefore('/')), null, terminal = false, size = 32.dp, radius = 10.dp)
            Column(Modifier.weight(1f)) {
                TitleMark(card.title, 15.sp, card.runner)
                Text(
                    listOf(card.tag, card.place, whenText(card.updated)).filter { it.isNotEmpty() }.joinToString(" · "),
                    color = p.mute,
                    fontSize = 12.5.sp,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        hits.forEach { hit ->
            Box(Modifier.fillMaxWidth().height(1.dp).background(p.line))
            val text = remember(hit) {
                buildAnnotatedString {
                    hit.parts.forEach { part -> if (part.hit) withStyle(SpanStyle(background = FIND_BACK)) { append(part.text) } else append(part.text) }
                }
            }
            Text(
                text,
                color = p.fg,
                fontSize = 14.sp,
                lineHeight = 21.sp,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.fillMaxWidth().clickable { onOpen(hit.item) }.padding(horizontal = 14.dp, vertical = 10.dp),
            )
        }
        if (more > 0) {
            Box(Modifier.fillMaxWidth().height(1.dp).background(p.line))
            Text(
                pluralStringResource(R.plurals.more_hits, more, more),
                color = p.accText,
                fontSize = 13.sp,
                modifier = Modifier.fillMaxWidth().clickable(onClick = onMore).padding(horizontal = 14.dp, vertical = 12.dp),
            )
        }
    }
}

/** 列表末尾：正在搜、没有匹配的。 */
@Composable
private fun End(page: TalkPage) {
    Row(
        Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = if (page.cards.isEmpty()) 56.dp else 18.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally),
    ) {
        if (page.busy) Spinner(14.dp)
        Text(page.end, color = kuai.mute, fontSize = 14.sp, textAlign = TextAlign.Center)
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
            TitleBar(talk.title, sub, onBack, leading = {
                ToolTile(Tool.Program(talk.agent), null, terminal = false, size = 32.dp, radius = 10.dp)
            }) {
                if (find.ready) BarButton(R.drawable.ic_search, stringResource(R.string.find_in_chat)) { find.show() }
            }
            // 底栏让开了导航条：里面的对话不再让
            Box(Modifier.weight(1f).fillMaxWidth().consumeWindowInsets(WindowInsets.navigationBars)) {
                CompositionLocalProvider(LocalChatFind provides find) {
                    ChatBody(core, host.id, talk.talk, tool = null, outside = talk.talk)
                }
            }
            error?.let { Strip(R.drawable.ic_triangle_alert, it) }
            Box(Modifier.fillMaxWidth().height(1.dp).background(p.line))
            Row(
                Modifier.fillMaxWidth().navigationBarsPadding().padding(start = 16.dp, end = 12.dp, top = 10.dp, bottom = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Text(
                    if (talk.canContinue) whenText(talk.updated) else stringResource(R.string.no_continue),
                    color = p.mute,
                    fontSize = 13.sp,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                if (talk.canContinue) {
                    FootButton(stringResource(R.string.continue_chat), primary = true, busy = busy) {
                        if (busy) return@FootButton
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
