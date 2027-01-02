package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.Kuai
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.HostStatus
import io.github.finmoor.kuai.core.MemShown
import io.github.finmoor.kuai.core.memBook
import io.github.finmoor.kuai.core.memFound
import io.github.finmoor.kuai.core.memHome
import io.github.finmoor.kuai.core.memHosts
import io.github.finmoor.kuai.core.memMain
import io.github.finmoor.kuai.core.memModelNote
import io.github.finmoor.kuai.core.memPlaceOf
import io.github.finmoor.kuai.core.memProgress
import io.github.finmoor.kuai.core.memSetup
import io.github.finmoor.kuai.core.memTidyLabel
import io.github.finmoor.kuai.core.memTurningOff
import io.github.finmoor.kuai.front.AiNow
import io.github.finmoor.kuai.front.MemAsk
import io.github.finmoor.kuai.front.MemBook
import io.github.finmoor.kuai.front.MemHome
import io.github.finmoor.kuai.front.MemItem
import io.github.finmoor.kuai.front.MemNote
import io.github.finmoor.kuai.front.MemPending
import io.github.finmoor.kuai.front.MemPick
import io.github.finmoor.kuai.front.MemProject
import io.github.finmoor.kuai.front.MemRun
import io.github.finmoor.kuai.front.MemSet
import io.github.finmoor.kuai.front.Tool
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

// 主机页 →「记忆」（同电脑版「管理此主机」的那一页），对话「详情」里点开的是同一份。总开关、各项目的清单、一个项目、一条在
// 这里，开启、使用范围、共用、整理、结果、新建和编辑在 MemoryEdit.kt。写什么字都由核心定（fr_front::memory），这里只画、只调接口。

/** 从哪个会话点开的。 */
internal class MemFrom(val id: String, val title: String)

/** 一个要确认的：[run] 是点了确认以后。 */
internal class MemAsked(val ask: MemAsk, val danger: Boolean, val run: () -> Unit)

/** 正在写的一条：[note] 空的是新建。 */
internal class MemWriting(val key: String, val note: MemNote?)

/** 几页共用的：主机上的清单，开着哪个弹层。`place` 都是核心认的 JSON。[on] 是看哪台上的（机器标识）：别的主机的也由 [host] 答，
 *  那台没连着照样看得到；空着是 [host] 自己的。 */
@Stable
internal class MemDesk(val core: Core, val host: String, private val scope: CoroutineScope, val from: MemFrom? = null, val on: String = "") {
    /** 主机回的那一份；没读到过是空的 */
    var shelf by mutableStateOf<String?>(null)
        private set
    /** 整理用得了的程序；没读到是空的 */
    var setting by mutableStateOf("")
        private set
    var error by mutableStateOf<String?>(null)
    /** 这里改过几次：看着的项目跟着重读 */
    var turn by mutableIntStateOf(0)
        private set

    /** 开着的弹层：开启，使用范围，和谁共用（项目的键）、整理哪个项目 */
    var opening by mutableStateOf(false)
    var ranging by mutableStateOf(false)
    var sharing by mutableStateOf<String?>(null)
    var tidying by mutableStateOf<String?>(null)
    var asked by mutableStateOf<MemAsked?>(null)
    /** 看着哪个项目整理的进度、结果 */
    var result by mutableStateOf<MemShown?>(null)

    /** 改动一个一个来：后点的不会先到 */
    private val order = Mutex()

    suspend fun load() = call { core.memoryList(host, on) }.fold({ put(it) }, { error = it.reason() })

    suspend fun loadPrograms() {
        call { core.memoryPrograms(host) }.onSuccess { setting = it }
    }

    private fun put(after: String) {
        shelf = after
        error = null
    }

    /** 让主机做一件事，回的是新的清单。没做成的回原因。 */
    suspend fun tried(block: () -> String): String? = order.withLock {
        call(block).fold({
            // 回的是 host 自己的清单
            if (on.isEmpty()) put(it) else load()
            turn++
            null
        }, { it.reason() })
    }

    /** 别的页面上改好了：清单和看着的项目都重读。那一页可能马上关掉，不在它那里等。 */
    fun reload() {
        turn++
        scope.launch { load() }
    }

    /** 同上，没做成的写在页面上。 */
    fun change(then: () -> Unit = {}, block: () -> String) {
        error = null
        scope.launch {
            val why = tried(block)
            if (why == null) then() else error = why
        }
    }

    /** 开总开关：先选使用范围，问导不导入 Claude Code 已有的。从会话里点开的还没读过清单。 */
    fun turnOn() {
        scope.launch {
            if (shelf == null) load()
            opening = shelf != null
        }
    }

    fun turnOff() {
        asked = MemAsked(memTurningOff(), danger = false) { change { core.memorySwitch(host, false, "", false) } }
    }

    /** 一个项目用不用记忆。 */
    fun use(key: String, on: Boolean, then: () -> Unit = {}) = change(then) { core.memoryUse(host, key, on) }

    /** 会话里、一个项目的页面上点的：总开关关着的开它，开着的用上这个项目。 */
    fun putToUse(book: String, then: () -> Unit) = if (memMain(book)) use(memBook(book, 0).project.key, true, then) else turnOn()

    fun set(next: MemSet) {
        val seen = shelf ?: return
        change { core.memorySet(host, seen, next) }
    }

    /** 只认自己配置文件的程序：先问能不能写（同「MCP」），同意了再读一遍清单。 */
    fun allow(one: MemPending) {
        val ask = MemAsk(one.ask.title, one.ask.body, one.ask.action)
        asked = MemAsked(ask, danger = false) {
            change {
                core.mcpSetAgree(host, one.id, true)
                core.memoryList(host, "")
            }
        }
    }

    fun act(key: String, name: String, act: String, then: () -> Unit = {}) = change(then) { core.memoryChange(host, key, name, act) }

    /** 换成只用于哪台（机器标识），空着是各台都用。 */
    fun only(key: String, name: String, machine: String) = change { core.memoryOnly(host, key, name, machine) }

    /** 被别的主机较新的取代了的那一份：换回来，或者不要了。 */
    fun settle(key: String, name: String, id: String, take: Boolean) = change { core.memorySettle(host, key, name, id, take) }

    fun drop(key: String, name: String, id: String, ask: MemAsk) {
        asked = MemAsked(ask, danger = true) { settle(key, name, id, false) }
    }

    /** 删除一条：先确认，别的主机跟着删的也写上。 */
    fun remove(key: String, one: MemItem, then: () -> Unit) {
        scope.launch {
            val ask = call { core.memoryRemoval(host, one.about, one.sync) }.getOrNull() ?: return@launch
            asked = MemAsked(ask, danger = true) { act(key, one.name, "remove", then) }
        }
    }
}

internal fun memSet(auto: Boolean? = null, every: UInt? = null, floor: UInt? = null, program: String? = null, now: AiNow = AiNow("", "", "", "")) =
    MemSet(auto, every, floor, program, now.seat, now.model, now.effort, now.tier)

/** 看着一个项目的样子：看过一条、看过结果回来还在。 */
@Stable
internal class MemView {
    var book by mutableStateOf<String?>(null)
    var kept by mutableStateOf(false)
    var query by mutableStateOf("")
    /** 点开的一条 */
    var open by mutableStateOf("")
    var writing by mutableStateOf<MemWriting?>(null)
    val scroll = ScrollState(0)
}

/** 开关、整理的设置各台共用，在电脑 [hub] 上改；项目按主机列。 */
@Composable
fun ProjectMemoryScreen(core: Core, hub: String, onBack: () -> Unit) {
    val scope = rememberCoroutineScope()
    val desks = rememberMemDesks(core, hub, scope)
    // 看着哪个项目、哪台上的；空的是清单
    var at by rememberSaveable { mutableStateOf("") }
    var on by rememberSaveable { mutableStateOf(hub) }
    val view = remember(at, on) { MemView() }
    val scroll = rememberScrollState()
    val one = desks.firstOrNull { it.id == on && at.isNotEmpty() } ?: desks.first()
    val live = desks.first().live
    MemFrame(one.desk, live) {
        if (at.isNotEmpty()) {
            MemProjectPage(one.desk, view, at, "", live) { at = "" }
        } else {
            BackHandler(onBack = onBack)
            MemList(desks, scroll, onOpen = { host, key ->
                on = host.id
                at = key
            }, onBack)
        }
    }
}

/** 电脑 [hub] 在前，共用设置的别的主机在后，都由电脑答。 */
@Composable
private fun rememberMemDesks(core: Core, hub: String, scope: CoroutineScope): List<HostDesk<MemDesk>> {
    val hosts by (LocalContext.current.applicationContext as Kuai).board.hosts.collectAsState()
    val main = remember(hub) { HostDesk(hub, MemDesk(core, hub, scope)) }
    val kept = remember(hub) { HashMap<String, HostDesk<MemDesk>>() }
    val mine = hosts.orEmpty().firstOrNull { it.id == hub }
    main.name = mine?.name.orEmpty()
    main.live = mine?.status is HostStatus.Connected
    val others = remember(main.desk.shelf) { main.desk.shelf?.let { memHosts(it) }.orEmpty() }
    val desks = listOf(main) + others.map { host ->
        kept.getOrPut(host.machine) {
            // 和 MCP、技能两页用同一个编号：选着哪台，换页还在
            HostDesk(hosts.orEmpty().firstOrNull { it.machine == host.machine }?.id ?: host.machine, MemDesk(core, hub, scope, on = host.machine))
        }.apply {
            name = host.name
            live = host.live
        }
    }
    val turn = syncTurn(hub)
    desks.forEach { one -> key(one.desk) { LaunchedEffect(one, main.live, turn) { if (main.live) one.desk.load() } } }
    return desks
}

/** 会话 [from] 的「详情」里、对话里写记忆的那一行点开的。后一种先看那一条，已经删掉的说一声，不看别的。 */
@Composable
internal fun MindScreen(core: Core, host: String, from: MemFrom, page: DetailPage.Mind, live: Boolean, onBack: () -> Unit) {
    val scope = rememberCoroutineScope()
    val desk = remember(core, host) { MemDesk(core, host, scope, from) }
    val view = remember(page) { MemView().apply { open = page.note } }
    val said = LocalDesk.current
    val gone = stringResource(R.string.mem_gone)
    // 只看头一次读到的：在这里删掉它以后留在列表上
    var looked by remember(page) { mutableStateOf(page.note.isEmpty()) }
    LaunchedEffect(view.book) {
        val book = view.book ?: return@LaunchedEffect
        if (looked) return@LaunchedEffect
        looked = true
        val one = memBook(book, 0)
        if ((one.lives + one.keeps).none { group -> group.items.any { it.name == page.note } }) {
            said?.say(gone)
            onBack()
        }
    }
    MemFrame(desk, live) { MemProjectPage(desk, view, page.project, page.dir, live, onBack) }
}

/** 整理的进度、结果盖住一整页，别的弹层叠在上面。 */
@Composable
private fun MemFrame(desk: MemDesk, live: Boolean, content: @Composable () -> Unit) {
    val result = desk.result
    if (result != null) MemResultPage(desk, result, live) { desk.result = null } else content()
    MemSheets(desk, live)
}

/** 开着的弹层：开启、使用范围、共用、整理、确认。 */
@Composable
internal fun MemSheets(desk: MemDesk, live: Boolean) {
    if (desk.opening) MemOnSheet(desk, live) { desk.opening = false }
    if (desk.ranging) MemRangeSheet(desk, live) { desk.ranging = false }
    desk.sharing?.let { key -> MemShareSheet(desk, key, live) { desk.sharing = null } }
    desk.tidying?.let { place -> MemTidySheet(desk, place, live) { desk.tidying = null } }
    desk.asked?.let { one ->
        Confirm(one.ask.title, one.ask.body, one.ask.action, danger = one.danger, onDismiss = { desk.asked = null }) {
            desk.asked = null
            one.run()
        }
    }
}

// ---------------- 清单 ----------------

@Composable
private fun MemList(desks: List<HostDesk<MemDesk>>, scroll: ScrollState, onOpen: (HostDesk<MemDesk>, String) -> Unit, onBack: () -> Unit) {
    val main = desks.first()
    val (desk, live) = main.desk to main.live
    val shelf = desk.shelf
    var query by rememberSaveable { mutableStateOf("") }
    val page = remember(shelf, query) { shelf?.let { memHome(it, query) } }
    LaunchedEffect(desk.error) { if (desk.error != null) scroll.animateScrollTo(0) }
    Page(head = { TopBar(stringResource(R.string.memories), onBack) }) { pad ->
        Rolling(pad, scroll) {
            ErrorLine(desk.error)
            if (shelf == null || page == null) {
                if (desk.error == null && live) Waiting(stringResource(R.string.reading))
                return@Rolling
            }
            SwitchRow(stringResource(R.string.mem_use), page.on, sub = page.note.ifEmpty { stringResource(R.string.mem_sub) }, enabled = live) {
                if (it) desk.turnOn() else desk.turnOff()
            }
            if (!page.on) return@Rolling
            ValueRow(stringResource(R.string.mcp_range), page.range, onClick = { desk.ranging = true })
            page.pending.forEach { one ->
                RowItem(one.title, sub = one.note, subLines = 3, lines = 2, lead = { ToolIco(Tool.Program(one.id), 20.dp, faint = true) }) {
                    TextLink(stringResource(R.string.mem_allow), enabled = live) { desk.allow(one) }
                }
            }
            MemProjects(desks, page, query, { query = it }, onOpen)
            MemSetupRows(desk, shelf, live, desks.size > 1)
            if (page.programs.isNotEmpty()) {
                SectionLabel(stringResource(R.string.ai_programs))
                page.programs.forEach { one ->
                    val logo = @Composable { ToolIco(Tool.Program(one.id), 20.dp, faint = !one.on) }
                    SwitchRow(one.name, one.on, sub = one.note.ifEmpty { null }, lead = logo, enabled = live) { on -> desk.change { desk.core.memoryProgram(desk.host, one.id, on) } }
                }
            }
            Lead(stringResource(R.string.mem_index_note), Modifier.padding(top = 10.dp))
            Spacer(Modifier.height(18.dp))
        }
    }
}

/** 各台上的项目：一台只列它有的，哪台都没有了的（仓库删了，主机移除了）归在末尾。 */
@Composable
private fun MemProjects(desks: List<HostDesk<MemDesk>>, page: MemHome, query: String, onQuery: (String) -> Unit, onOpen: (HostDesk<MemDesk>, String) -> Unit) {
    val main = desks.first()
    val many = desks.size > 1
    val homes = desks.map { one -> key(one.id) { remember(one.desk.shelf, query) { one.desk.shelf?.let { memHome(it, query) } } } }
    val rows = @Composable { one: HostDesk<MemDesk>, list: List<MemProject> ->
        list.forEach { row -> MemRow(row, main.live, onUse = { one.desk.use(row.key, true) }) { onOpen(one, row.key) } }
    }
    val lost = if (many) page.rows.filter { it.dir.isEmpty() } else emptyList()
    ByHost(
        desks,
        stringResource(R.string.mem_projects),
        stringResource(if (query.isNotBlank()) R.string.mcp_range_miss else R.string.no_memories),
        stays = true,
        rest = if (lost.isEmpty()) null else stringResource(R.string.mem_elsewhere) to HostPart(lost.size) { rows(main, lost) },
        top = { if (homes.any { it?.filter == true }) SearchField(query, stringResource(R.string.mcp_range_filter), onChange = onQuery) },
    ) { one ->
        val home = homes[desks.indexOf(one)] ?: return@ByHost null
        val list = if (many) home.rows.filter { it.dir.isNotEmpty() } else home.rows
        HostPart(list.size) {
            if (one != main) ErrorLine(one.desk.error)
            rows(one, list)
            if (home.idle.isNotEmpty()) Lead(home.idle, Modifier.padding(top = 6.dp))
        }
    }
}

/** 清单的一行：名称下面是要留意的，平常的写有几条；没在用的右边是「使用」。 */
@Composable
private fun MemRow(row: MemProject, live: Boolean, onUse: () -> Unit, onOpen: () -> Unit) {
    val warn = listOf(row.trouble.takeIf { row.warn }.orEmpty(), row.full, row.asked, row.trouble).firstOrNull { it.isNotEmpty() }
    val sub = when {
        row.run.isNotEmpty() -> row.run
        warn != null -> warn
        row.news -> stringResource(R.string.mem_tidied)
        else -> listOf(row.line, row.talks).filter { it.isNotEmpty() }.joinToString(" · ")
    }
    RowItem(
        row.name,
        sub = sub,
        subLines = 2,
        subColor = if (warn != null && row.run.isEmpty() && (row.warn || warn != row.trouble)) kuai.wait else null,
        icon = R.drawable.ic_folder_git_2,
        onClick = if (row.open) onOpen else null,
    ) {
        if (row.run.isNotEmpty()) Sticks(20.dp)
        if (row.on) Ico(R.drawable.ic_chevron_right, kuai.dim, 16.dp) else TextLink(stringResource(R.string.use), enabled = live, onClick = onUse)
    }
}

/** 自动整理的几项。 */
@Composable
private fun MemSetupRows(desk: MemDesk, shelf: String, live: Boolean, many: Boolean) {
    val setup = remember(shelf, desk.setting) { memSetup(shelf, desk.setting) }
    var picking by remember { mutableStateOf<Picking?>(null) }
    var writer by remember { mutableStateOf(false) }
    LaunchedEffect(desk, live) { if (live) desk.loadPrograms() }
    val (every, floor) = stringResource(R.string.mem_every) to stringResource(R.string.mem_floor)
    SectionLabel(stringResource(R.string.mem_auto))
    SwitchRow(stringResource(R.string.mem_auto), setup.auto, sub = stringResource(if (many) R.string.mem_auto_each else R.string.mem_auto_note), enabled = live) { desk.set(memSet(auto = it)) }
    if (setup.auto) {
        ValueRow(every, setup.every, onClick = if (live) ({ picking = Picking(every, setup.everys) { memSet(every = it) } }) else null)
        ValueRow(floor, setup.floor, onClick = if (live) ({ picking = Picking(floor, setup.floors) { memSet(floor = it) } }) else null)
    }
    ValueRow(stringResource(R.string.mem_model), setup.model, sub = remember(shelf, desk.setting) { memModelNote(shelf, desk.setting) }, onClick = if (live) ({ writer = true }) else null)
    picking?.let { one ->
        PickSheet(one.title, { picking = null }) {
            one.list.forEach { pick ->
                PickLine(pick.label, pick.on) {
                    picking = null
                    desk.set(one.set(pick.value))
                }
            }
        }
    }
    if (writer) MemWriterSheet(desk, live) { writer = false }
}

private class Picking(val title: String, val list: List<MemPick>, val set: (UInt) -> MemSet)

// ---------------- 一个项目 ----------------

/** 停手多久（毫秒）才去搜 */
private const val PAUSE = 300L

/** [key] 是项目的键；空着的照目录 [dir] 找。 */
@Composable
private fun MemProjectPage(desk: MemDesk, view: MemView, key: String, dir: String, live: Boolean, onBack: () -> Unit) {
    var error by remember { mutableStateOf<String?>(null) }
    val turn = syncTurn(desk.host)
    LaunchedEffect(desk, live, turn, desk.turn) {
        if (!live) return@LaunchedEffect
        call { desk.core.memoryBook(desk.host, key, dir, "", desk.on) }.fold({
            error = null
            // 没有这个项目了（从别处删掉的）：回去
            if (it == null) onBack() else view.book = it
        }, { error = it.reason() })
    }
    val raw = view.book
    val book = remember(raw) { raw?.let { memBook(it, zoneMinutes()) } }
    // 搜的时候连归档的一起，由主机找
    var found by remember { mutableStateOf<List<MemItem>?>(null) }
    val words = view.query.trim()
    LaunchedEffect(words, raw, live) {
        if (words.isEmpty() || !live) {
            found = null
            return@LaunchedEffect
        }
        delay(PAUSE)
        call { desk.core.memoryBook(desk.host, key, dir, words, desk.on) }.fold(
            { found = it?.let { got -> memFound(got, zoneMinutes()) } },
            { error = it.reason() },
        )
    }
    if (raw == null || book == null) {
        BackHandler(onBack = onBack)
        Page(head = { TopBar(stringResource(R.string.memories), onBack) }) { pad ->
            Below(pad) {
                ErrorLine(error)
                if (error == null && live) Waiting(stringResource(R.string.reading))
            }
        }
        return
    }
    val writing = view.writing
    val items = remember(book, found) { found ?: (book.lives + book.keeps).flatMap { it.items } }
    val one = items.firstOrNull { it.name == view.open }
    when {
        writing != null -> MemWritePage(desk, writing, live, onDone = { view.open = it }) { view.writing = null }
        one != null -> MemNotePage(desk, view, book, raw, one, live) { view.open = "" }
        else -> MemBookPage(desk, view, book, raw, found, error, live, onBack)
    }
}

@Composable
private fun MemBookPage(
    desk: MemDesk,
    view: MemView,
    book: MemBook,
    raw: String,
    found: List<MemItem>?,
    error: String?,
    live: Boolean,
    onBack: () -> Unit,
) {
    BackHandler(onBack = onBack)
    val p = kuai
    val project = book.project
    val place = remember(raw) { memPlaceOf(raw) }
    val said = LocalDesk.current
    val used = stringResource(R.string.mem_used)
    var menu by remember { mutableStateOf(false) }
    var held by remember { mutableStateOf(false) }
    LaunchedEffect(desk.error) { if (desk.error != null) view.scroll.animateScrollTo(0) }
    val run = rememberRun(raw)
    val tidy = { desk.tidying = place }
    val result = { desk.result = MemShown(project.key, 0uL) }
    Page(head = {
        TopBar(project.name, onBack, trail = if (!live) null else ({
            if (book.edit) BarButton(R.drawable.ic_plus, stringResource(R.string.mem_new)) { view.writing = MemWriting(project.key, null) }
            BarButton(R.drawable.ic_ellipsis, stringResource(R.string.more)) { menu = true }
        }))
    }) { pad ->
        Rolling(pad, view.scroll) {
            ErrorLine(desk.error ?: error)
            if (!project.on) {
                val main = remember(raw) { memMain(raw) }
                Notice(R.drawable.ic_info, stringResource(if (main) R.string.mem_unused_note else R.string.mem_off_note), p.mute) {
                    TextLink(stringResource(if (main) R.string.use else R.string.mem_turn_on), enabled = live) { desk.putToUse(raw) { said?.say(used) } }
                }
            }
            if (run != null) {
                RowItem(project.run, size = 15.sp, sub = run.now, lead = { Sticks(20.dp) }, onClick = result) { Ico(R.drawable.ic_chevron_right, p.dim, 16.dp) }
            }
            if (book.full.isNotEmpty()) {
                Notice(R.drawable.ic_triangle_alert, book.full) { TextLink(memTidyLabel(), enabled = live && !book.busy, onClick = tidy) }
            }
            if (project.trouble.isNotEmpty()) {
                val (icon, tint) = if (project.warn) R.drawable.ic_triangle_alert to p.wait else R.drawable.ic_info to p.mute
                // 停在半路的，「继续整理…」在结果那一页上
                Notice(icon, project.trouble, tint) {
                    if (project.halted) {
                        TextLink(stringResource(R.string.mem_see_result), enabled = live, onClick = result)
                    } else if (project.tidy.isNotEmpty()) {
                        TextLink(project.tidy, enabled = live && !book.busy, onClick = tidy)
                    }
                }
            }
            val news = if (project.news) stringResource(R.string.mem_tidied) else project.asked
            if (news.isNotEmpty()) {
                Notice(R.drawable.ic_sparkles, news, p.mute) {
                    TextLink(stringResource(R.string.mem_see_result), enabled = live, onClick = result)
                }
            }
            if (book.held.isNotEmpty()) {
                Notice(R.drawable.ic_shield_alert, book.held) { TextLink(stringResource(R.string.mem_see)) { held = true } }
            }
            book.seats.forEach { seat ->
                RowItem(seat.host, size = 14.5.sp, sub = seat.dir, off = !seat.live) { if (!seat.live) Tail(stringResource(R.string.not_connected)) }
            }
            SearchField(view.query, stringResource(R.string.search)) { view.query = it }
            if (found == null) {
                val tabs = listOf(R.string.mem_live to book.live, R.string.archived to book.kept).map { (name, count) -> "${stringResource(name)} $count" }
                Segments(tabs, if (view.kept) 1 else 0, Modifier.padding(horizontal = EDGE, vertical = 4.dp).fillMaxWidth()) { view.kept = it == 1 }
            }
            when {
                found != null -> {
                    if (found.isEmpty()) Lead(stringResource(R.string.mem_not_found, view.query.trim()), Modifier.padding(top = 8.dp))
                    found.forEach { MemLine(it) { view.open = it.name } }
                }
                else -> {
                    val groups = if (view.kept) book.keeps else book.lives
                    if (groups.isEmpty()) Lead(stringResource(if (view.kept) R.string.mem_none_kept else R.string.no_memories), Modifier.padding(top = 8.dp))
                    groups.forEach { group ->
                        SectionLabel(group.title)
                        group.items.forEach { MemLine(it) { view.open = it.name } }
                    }
                }
            }
            Lead(listOf(book.note, book.last).filter { it.isNotEmpty() }.joinToString(" · "), Modifier.padding(top = 14.dp))
            Spacer(Modifier.height(18.dp))
        }
    }
    if (menu) MemMenu(desk, view, book, place, live) { menu = false }
    if (held) Sheet({ held = false }, book.held, scroll = true) { Mono(book.holds.joinToString("\n")) }
}

/** 正在整理的是 [book] 这个项目：做到哪了，写着用了多久，每秒重算；不是的是空的。 */
@Composable
internal fun rememberRun(book: String?): MemRun? {
    var beat by remember { mutableIntStateOf(0) }
    val run = remember(book, beat) { book?.let { memProgress(it, zoneMinutes()) } }
    LaunchedEffect(run != null) {
        if (run != null) while (true) {
            delay(1000)
            beat++
        }
    }
    return run
}

/** 列表里的一条：说明，下面是谁记的、什么时候。 */
@Composable
private fun MemLine(one: MemItem, onClick: () -> Unit) {
    RowItem(
        one.about,
        lines = 2,
        sub = listOf(one.by.text, one.host, one.`when`).filter { it.isNotEmpty() }.joinToString(" · "),
        subLead = if (one.by.logo.isEmpty()) null else ({ ToolIco(Tool.Program(one.by.logo), 13.dp) }),
        onClick = onClick,
    ) { if (one.mark.isNotEmpty()) Tail(one.mark, if (one.warn) kuai.wait else kuai.mute) }
}

/** 项目页右上角的「更多」。 */
@Composable
private fun MemMenu(desk: MemDesk, view: MemView, book: MemBook, place: String, live: Boolean, onDismiss: () -> Unit) {
    val nav = LocalFileNav.current
    val name = book.project.name
    val pick = { act: () -> Unit ->
        onDismiss()
        act()
    }
    Sheet(onDismiss, name) {
        if (book.edit) {
            MenuRow(R.drawable.ic_plus, stringResource(R.string.mem_new)) { pick { view.writing = MemWriting(book.project.key, null) } }
            if (book.project.tidy.isNotEmpty() && !book.busy) MenuRow(R.drawable.ic_sparkles, book.project.tidy) { pick { desk.tidying = place } }
        }
        if (book.tidied) MenuRow(R.drawable.ic_list_checks, stringResource(R.string.mem_last_result)) { pick { desk.result = MemShown(book.project.key, 0uL) } }
        if (book.fresh.isNotEmpty()) {
            MenuRow(R.drawable.ic_download, book.fresh) { pick { desk.change { desk.core.memoryImport(desk.host, book.project.key) } } }
        }
        if (nav != null && book.files.isNotEmpty()) {
            MenuRow(R.drawable.ic_folder, stringResource(R.string.mem_files)) { pick { nav.push(FilePage.Browse(book.files, name, "")) } }
        }
        if (book.project.on) {
            MenuSep()
            MenuRow(R.drawable.ic_link, stringResource(R.string.mem_share)) { pick { desk.sharing = book.project.key } }
            MenuRow(R.drawable.ic_x, stringResource(R.string.mem_leave)) { pick { if (live) desk.use(book.project.key, false) } }
        }
    }
}

// ---------------- 一条 ----------------

@Composable
private fun MemNotePage(desk: MemDesk, view: MemView, book: MemBook, raw: String, one: MemItem, live: Boolean, onBack: () -> Unit) {
    BackHandler(onBack = onBack)
    val p = kuai
    val key = book.project.key
    var note by remember(one.name) { mutableStateOf<MemNote?>(null) }
    var error by remember(one.name) { mutableStateOf<String?>(null) }
    var menu by remember { mutableStateOf(false) }
    var fitting by remember { mutableStateOf(false) }
    // 看着被取代了的哪一份
    var at by remember(one.name) { mutableStateOf<String?>(null) }
    val scroll = rememberScrollState()
    LaunchedEffect(one.name, raw, live) {
        if (live) call { desk.core.memoryRead(desk.host, key, one.name, raw, zoneMinutes()) }.fold({
            note = it
            error = null
        }, { error = it.reason() })
    }
    LaunchedEffect(desk.error) { if (desk.error != null) scroll.animateScrollTo(0) }
    val read = note
    val other = read?.others?.firstOrNull { it.id == at }
    BackHandler(other != null) { at = null }
    Page(head = {
        TopBar(read?.kind ?: stringResource(R.string.memories), onBack, trail = if (!live) null else ({
            BarButton(R.drawable.ic_ellipsis, stringResource(R.string.more)) { menu = true }
        }))
    }) { pad ->
        Rolling(pad, scroll) {
            ErrorLine(desk.error ?: error)
            Text(other?.about ?: one.about, color = p.fg, fontSize = 18.sp, lineHeight = 27.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(start = EDGE, end = EDGE, top = 4.dp))
            RowItem(
                listOf(one.by.text, one.host, one.`when`, one.mark).filter { it.isNotEmpty() }.joinToString(" · "),
                size = 14.5.sp,
                lines = 2,
                off = true,
                lead = if (one.by.logo.isEmpty()) null else ({ ToolIco(Tool.Program(one.by.logo), 16.dp) }),
            )
            if (read == null) {
                if (error == null && live) Waiting(stringResource(R.string.reading))
                return@Rolling
            }
            book.fors.firstOrNull { it.machine == one.only }?.let { now ->
                ValueRow(stringResource(R.string.mem_fors), now.label, onClick = if (live && book.edit) ({ fitting = true }) else null)
            }
            if (other != null) {
                Notice(R.drawable.ic_info, other.title, p.mute) { TextLink(stringResource(R.string.mem_back)) { at = null } }
                Row(Modifier.padding(horizontal = EDGE), horizontalArrangement = Arrangement.spacedBy(18.dp)) {
                    if (book.edit) TextLink(stringResource(R.string.mem_take), enabled = live) { desk.settle(key, one.name, other.id, true) }
                    val ask = MemAsk(stringResource(R.string.mem_drop_ask), stringResource(R.string.mem_drop_note), stringResource(R.string.mem_drop_do))
                    TextLink(stringResource(R.string.mem_drop), enabled = live) { desk.drop(key, one.name, other.id, ask) }
                }
            } else if (read.others.isNotEmpty()) {
                Notice(R.drawable.ic_triangle_alert, read.replaced) { TextLink(stringResource(R.string.mem_see)) { at = read.others.first().id } }
            }
            if (read.tied.isNotEmpty() && other == null) {
                Notice(R.drawable.ic_info, read.tied, p.mute) {
                    if (book.edit) TextLink(read.tie, enabled = live) { desk.only(key, one.name, read.tieTo) }
                }
            }
            val quote = other?.quote ?: read.quote
            if (quote.isNotEmpty()) {
                SectionLabel(stringResource(R.string.mem_quote))
                Lead(quote, color = p.fg)
            }
            Column(Modifier.padding(horizontal = EDGE, vertical = 6.dp)) { Markdown(other?.text ?: read.text) }
            Text(read.file, color = p.dim, fontSize = 13.sp, fontFamily = FontFamily.Monospace, modifier = Modifier.padding(horizontal = EDGE, vertical = 10.dp))
            Spacer(Modifier.height(18.dp))
        }
    }
    if (fitting) PickSheet(stringResource(R.string.mem_fors), { fitting = false }) {
        book.fors.forEach { host ->
            PickLine(host.label, host.machine == one.only) {
                fitting = false
                desk.only(key, one.name, host.machine)
            }
        }
    }
    if (!menu) return
    val pick = { act: () -> Unit ->
        menu = false
        act()
    }
    Sheet({ menu = false }, one.about) {
        if (book.edit) {
            MenuRow(R.drawable.ic_pen, stringResource(R.string.notify_edit)) { pick { if (read != null) view.writing = MemWriting(key, read) } }
            if (!one.archived) {
                val (name, act) = if (one.pinned) R.string.mem_unpin to "unpin" else R.string.mem_pin to "pin"
                MenuRow(R.drawable.ic_pin, stringResource(name)) { pick { desk.act(key, one.name, act) } }
            }
            val (name, act) = if (one.archived) R.string.mem_restore to "restore" else R.string.archive to "archive"
            MenuRow(R.drawable.ic_archive, stringResource(name)) { pick { desk.act(key, one.name, act, onBack) } }
        }
        MenuRow(R.drawable.ic_trash, stringResource(R.string.delete_ellipsis), danger = true) { pick { desk.remove(key, one, onBack) } }
    }
}
