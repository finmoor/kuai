package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.McpAdopted
import io.github.finmoor.kuai.core.McpSpot
import io.github.finmoor.kuai.core.mcpAdd
import io.github.finmoor.kuai.core.mcpAdded
import io.github.finmoor.kuai.core.mcpAgree
import io.github.finmoor.kuai.core.mcpAllow
import io.github.finmoor.kuai.core.mcpRenew
import io.github.finmoor.kuai.core.mcpCheckable
import io.github.finmoor.kuai.core.mcpDraftEdit
import io.github.finmoor.kuai.core.mcpDropping
import io.github.finmoor.kuai.core.mcpElsewhere
import io.github.finmoor.kuai.core.mcpHosts
import io.github.finmoor.kuai.core.mcpOne
import io.github.finmoor.kuai.core.mcpPage
import io.github.finmoor.kuai.core.mcpRange
import io.github.finmoor.kuai.core.mcpTakeover
import io.github.finmoor.kuai.core.mcpThere
import io.github.finmoor.kuai.front.McpAct
import io.github.finmoor.kuai.front.McpAllow
import io.github.finmoor.kuai.front.McpAsk
import io.github.finmoor.kuai.front.McpDraft
import io.github.finmoor.kuai.front.McpElse
import io.github.finmoor.kuai.front.McpHost
import io.github.finmoor.kuai.front.McpLook
import io.github.finmoor.kuai.front.McpOne
import io.github.finmoor.kuai.front.McpOwn
import io.github.finmoor.kuai.front.McpRow
import io.github.finmoor.kuai.front.McpSeat
import io.github.finmoor.kuai.front.McpState
import io.github.finmoor.kuai.front.McpTone
import io.github.finmoor.kuai.front.Tool
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

// 主机页 →「MCP」（同电脑版「管理此主机」的那一页）：由 Kuai 启动的会话用的 MCP 服务。清单、单个服务在这里，添加、编辑、
// 接管各程序自己配的在 McpAdd.kt，登录在 McpLogin.kt。写什么字、点了是什么都由核心定（fr_front::mcp），这里只画、只调接口。

/** 一个要确认的：[run] 是点了确认以后。 */
internal class McpAsked(val ask: McpAsk, val danger: Boolean = false, val run: () -> Unit)

/** 主机上的清单，几页共用。改动都回改完以后的那一份，整个换掉；没成的写原因，再读一遍。 */
@Stable
internal class McpDesk(val core: Core, val host: String, internal val scope: CoroutineScope, internal val late: String) {
    /** 主机回的那一份（核心认的 JSON）；没读到过是空的 */
    var board by mutableStateOf<String?>(null)
        private set
    var error by mutableStateOf<String?>(null)
    /** 正在检查哪几个 */
    var checking by mutableStateOf<List<String>>(emptyList())
        private set
    var asked by mutableStateOf<McpAsked?>(null)
    /** 正在退出登录 */
    var leaving by mutableStateOf(false)
        private set

    /** 改动一个一个来：后点的不会先到 */
    private val order = Mutex()

    suspend fun load() = call { core.mcpList(host) }.fold({
        board = it
        error = null
    }, { error = it.reason() })

    /** 没成：写原因，再读一遍。 */
    suspend fun failed(why: Throwable) {
        call { core.mcpList(host) }.onSuccess { board = it }
        error = why.reason()
    }

    private suspend fun tried(block: () -> String): Boolean = call(block).fold({
        board = it
        true
    }, {
        failed(it)
        false
    })

    /** 让主机做一个改动，做成了接着 [then]。 */
    fun change(then: () -> Unit = {}, block: () -> String) {
        error = null
        scope.launch { if (order.withLock { tried(block) }) then() }
    }

    /** 连一次看通不通：等到检查完才回来，其间这几行写「正在检查…」。 */
    fun check(ids: List<String>) {
        val fresh = ids - checking.toSet()
        if (fresh.isEmpty()) return
        checking = checking + fresh
        scope.launch {
            tried { core.mcpProbe(host, fresh) }
            checking = checking - fresh.toSet()
        }
    }

    /** 退出登录：要连网，不排在改动里。 */
    fun logout(id: String) {
        if (leaving) return
        leaving = true
        error = null
        scope.launch {
            tried { core.mcpLogout(host, id) }
            leaving = false
        }
    }

    /** 加好、改好以后回来的那一份：收下，检查新来的（[id] 是改的那个）。 */
    fun saved(after: String, id: String = "") {
        val before = board.orEmpty()
        board = after
        error = null
        check(if (id.isEmpty()) mcpAdded(before, after) else listOf(id))
    }

    /** 点了程序的开关。 */
    fun flip(id: String, seat: McpSeat) = when (seat.look) {
        McpLook.ON, McpLook.OFF -> turn(id, seat.id, seat.look == McpLook.OFF)
        McpLook.AGREE -> agree(id, seat)
        McpLook.OWN -> takeOver(id, seat.id)
        McpLook.ABSENT, McpLook.UNSUPPORTED -> {}
    }

    private fun turn(id: String, program: String, on: Boolean) = change { core.mcpSwitch(host, id, program, on) }

    /** 只认自己配置文件的程序：先问能不能写。 */
    private fun agree(id: String, seat: McpSeat) {
        val ask = mcpAgree(board.orEmpty(), seat.id, true) ?: return
        asked = McpAsked(ask) {
            change({ if (!seat.on) turn(id, seat.id, true) }) { core.mcpSetAgree(host, seat.id, true) }
        }
    }

    fun stopWriting(program: String) {
        val ask = mcpAgree(board.orEmpty(), program, false) ?: return
        asked = McpAsked(ask, danger = true) { change { core.mcpSetAgree(host, program, false) } }
    }

    /** 程序自己配着同名的：移到 Kuai，之后照开关来。 */
    fun takeOver(id: String, program: String) {
        val seen = board.orEmpty()
        val ask = mcpTakeover(seen, id, program) ?: return
        asked = McpAsked(ask) { settle({ turnOn(id, program) }) { core.mcpTakeOver(host, seen, id, program) } }
    }

    /** 从各程序自己的配置里去掉一行。 */
    fun drop(own: McpOwn) {
        val seen = board.orEmpty()
        val ask = mcpDropping(seen, own.key) ?: return
        asked = McpAsked(ask, danger = true) { settle { core.mcpDrop(host, seen, own.key) } }
    }

    /** 做接管、移除，都成了接着 [then]；没成的写原因。 */
    private fun settle(then: () -> Unit = {}, block: () -> McpAdopted) {
        error = null
        scope.launch {
            order.withLock { call(block) }.fold({ got ->
                board = got.board
                val bad = got.done.filter { it.bad }
                if (bad.isEmpty()) then() else error = bad.joinToString("\n") { listOf(it.text, it.backup).filled("\n") }
            }, { failed(it) })
        }
    }

    private fun turnOn(id: String, program: String) {
        val row = mcpPage(board.orEmpty(), emptyList()).rows.firstOrNull { it.id == id }
        val seat = row?.seats?.firstOrNull { it.id == program } ?: return
        if (seat.look == McpLook.AGREE || seat.look == McpLook.OFF) flip(id, seat)
    }

    fun remove(id: String) {
        val seen = board.orEmpty()
        scope.launch {
            val ask = call { core.mcpRemoval(host, seen, id) }.getOrNull() ?: return@launch
            asked = McpAsked(ask, danger = true) { change { core.mcpRemove(host, id) } }
        }
    }
}

/** 各台的清单，交给核心。 */
@Composable
private fun spotsOf(desks: List<HostDesk<McpDesk>>): List<McpSpot> {
    val off = stringResource(R.string.not_connected)
    return desks.map { McpSpot(it.name, it.desk.board, it.desk.checking, if (it.live) "" else off) }
}

/** 不空的几段连起来。 */
internal fun List<String>.filled(by: String = " · ") = filter { it.isNotEmpty() }.joinToString(by)

/** `live`：连着；`onPlugins`：去「插件」（由插件提供的在那里管）。 */
@Composable
fun McpScreen(core: Core, host: String, live: Boolean, onPlugins: () -> Unit, onBack: () -> Unit) {
    val scope = rememberCoroutineScope()
    val late = stringResource(R.string.mcp_login_late)
    val desks = rememberDesks(host, core::canMcp, { McpDesk(core, it, scope, late) }) { it.load() }
    // 开着的那一页是哪台上的；共用的都在电脑上看
    var on by rememberSaveable { mutableStateOf(host) }
    val main = desks.first()
    val now = desks.firstOrNull { it.id == on } ?: main
    val desk = now.desk
    // 开着哪一页：空的是清单，`add`、它里面的 `add/sources`，`s/<编号>` 是单个服务
    var at by rememberSaveable { mutableStateOf("") }
    // 添加页的输入框里写着的：打开表单再回来还在。粘贴的可能带着密钥，不存进系统保管的界面状态
    var typed by remember { mutableStateOf("") }
    val picks = remember(typed) { McpPicks() }
    val shelf = remember(core, host, at.startsWith("add")) { SourceShelf(core, host, mcp = true, scope) }
    var form by remember { mutableStateOf<McpDraft?>(null) }
    var allowing by remember { mutableStateOf<McpAllow?>(null) }
    var signing by remember { mutableStateOf<McpSignIn?>(null) }
    // 正在接管各程序自己配的哪一行，空着是全部
    var adopting by remember { mutableStateOf<String?>(null) }
    val scroll = rememberScrollState()
    fun home() {
        at = ""
        typed = ""
    }
    fun act(row: McpRow, one: HostDesk<McpDesk> = now) {
        on = one.id
        val desk = one.desk
        when (row.state.act) {
            McpAct.ALLOW -> allowing = mcpAllow(desk.board.orEmpty(), row.id)
            McpAct.FILL -> form = mcpDraftEdit(desk.board.orEmpty(), row.id)
            McpAct.RETRY -> desk.check(listOf(row.id))
            McpAct.LOGIN -> signing = McpSignIn(listOf(one), row.id, row.name)
            McpAct.UPDATE -> allowing = mcpRenew(desk.board.orEmpty(), row.id)
            McpAct.NONE -> {}
        }
    }
    val draft = form
    val sign = signing
    val own = adopting
    when {
        own != null -> McpAdoptPage(desk, own, now.live) { adopting = null }
        sign != null -> McpLoginPage(sign) { signing = null }
        // 好几条里的一条填好了还留在添加页，加完剩下的
        draft != null -> McpForm(desk, draft, now.live, onBack = { form = null }) {
            form = null
            if (at == "add" && mcpAdd(desk.board.orEmpty(), typed).entries.size < 2) home()
        }
        at == "add" -> McpAddPage(desk, live, typed, { typed = it }, picks, shelf, onForm = { form = it }, onSources = { at = "add/sources" }, onDone = ::home, onBack = ::home)
        at == "add/sources" -> SourcesScreen(core, host, live) { at = "add" }
        at.startsWith("s/") -> McpOnePage(
            now,
            desks,
            at.removePrefix("s/"),
            { act(it) },
            onRenew = { allowing = mcpRenew(desk.board.orEmpty(), it) },
            onEdit = { form = it },
            onLogin = { row, hosts -> signing = McpSignIn(hosts, row.id, row.name) },
            onPlugins,
            onBack = ::home,
        )
        else -> {
            BackHandler(onBack = onBack)
            val open = { one: HostDesk<McpDesk>, page: String ->
                on = one.id
                at = page
            }
            McpList(desks, { one, row -> act(row, one) }, scroll, open, onAdopt = { one, key ->
                on = one.id
                adopting = key
            }, onBack)
        }
    }
    allowing?.let { view ->
        // 新版多出来的变量接着填
        McpAllowSheet(desk, view, now.live, { form = mcpDraftEdit(desk.board.orEmpty(), view.id) }) { allowing = null }
    }
    desks.forEach { host ->
        val one = host.desk.asked ?: return@forEach
        Confirm(
            one.ask.title,
            listOf(one.ask.body, one.ask.lines.joinToString("\n")).filled("\n\n"),
            one.ask.action,
            danger = one.danger,
            onDismiss = { host.desk.asked = null },
        ) {
            host.desk.asked = null
            one.run()
        }
    }
}

// ---------------- 小件 ----------------

/** 名称后面的小字：「插件」「已停用」、传输方式。 */
@Composable
internal fun McpChip(text: String) {
    if (text.isNotEmpty()) Text(text, color = kuai.dim, fontSize = 13.sp, maxLines = 1, modifier = Modifier.padding(start = 8.dp))
}

@Composable
private fun toneColor(tone: McpTone): Color? = when (tone) {
    McpTone.WARN -> kuai.wait
    McpTone.BAD -> kuai.bad
    McpTone.PLAIN, McpTone.BUSY -> null
}

/** 状态旁边的按钮写什么；空的没有按钮。 */
@Composable
private fun actText(desk: McpDesk, state: McpState): String = when (state.act) {
    McpAct.ALLOW -> stringResource(R.string.mcp_confirm)
    McpAct.FILL -> stringResource(R.string.mcp_fill)
    McpAct.RETRY -> stringResource(R.string.retry)
    McpAct.LOGIN -> if (desk.core.canMcpLogin(desk.host)) stringResource(R.string.mcp_login_ellipsis) else ""
    McpAct.UPDATE -> stringResource(R.string.mcp_update)
    McpAct.NONE -> ""
}

// ---------------- 清单 ----------------

@Composable
private fun McpList(
    desks: List<HostDesk<McpDesk>>,
    act: (HostDesk<McpDesk>, McpRow) -> Unit,
    scroll: ScrollState,
    onOpen: (HostDesk<McpDesk>, String) -> Unit,
    onAdopt: (HostDesk<McpDesk>, String) -> Unit,
    onBack: () -> Unit,
) {
    val main = desks.first()
    val (desk, live) = main.desk to main.live
    val board = desk.board
    val page = remember(board, desk.checking) { board?.let { mcpPage(it, desk.checking) } }
    val able = remember(board) { board?.let { mcpCheckable(it) }.orEmpty() }
    var own by remember { mutableStateOf<Pair<HostDesk<McpDesk>, McpOwn>?>(null) }
    LaunchedEffect(desk.error) { if (desk.error != null) scroll.animateScrollTo(0) }
    Page(head = {
        TopBar("MCP", onBack, trail = if (page == null || !live) null else ({
            if (able.isNotEmpty()) {
                BarButton(R.drawable.ic_refresh_cw, stringResource(R.string.mcp_check), busy = desk.checking.isNotEmpty()) { desk.check(able) }
            }
            BarButton(R.drawable.ic_plus, stringResource(R.string.mcp_add_title)) { onOpen(main, "add") }
        }))
    }) { pad ->
        Rolling(pad, scroll) {
            Lead(stringResource(R.string.mcp_sub))
            ErrorLine(desk.error)
            if (page == null) {
                if (desk.error == null && live) Waiting(stringResource(R.string.reading))
                return@Rolling
            }
            if (page.rows.isEmpty()) Lead(stringResource(R.string.mcp_none))
            val spots = spotsOf(desks)
            val others = remember(board, spots) { mcpElsewhere(board.orEmpty(), spots) }
            desks.forEach { host ->
                // 别的主机上只有那台能用的，接在后面
                val there = if (host == main) page else remember(host.desk.board, host.name, host.desk.checking) { host.desk.board?.let { mcpThere(it, host.name, host.desk.checking) } }
                there?.rows?.forEachIndexed { at, row ->
                    val other = if (host == main) others.getOrNull(at) else null
                    McpLine(host.desk, row, other, host.live, { act(host, row) }) { onOpen(host, "s/${row.id}") }
                }
            }
            var owns = false
            ByHost(desks, stringResource(R.string.mcp_own), stringResource(R.string.mcp_own_none)) { host ->
                val mine = remember(host.desk.board) { host.desk.board?.let { mcpPage(it, emptyList()) } } ?: return@ByHost null
                owns = owns || mine.own.isNotEmpty()
                val adopt = @Composable { TextLink(stringResource(R.string.mcp_adopt_all), enabled = host.live) { onAdopt(host, "") } }
                HostPart(mine.own.size, adopt.takeIf { mine.adoptable >= 2u }) {
                    if (host != main) ErrorLine(host.desk.error)
                    mine.own.forEach { one ->
                        RowItem(one.name, sub = one.by, lead = { MarkTile(one.mark) }, beside = { McpChip(one.tag) }, onClick = { own = host to one })
                    }
                }
            }
            if (owns) Lead(stringResource(R.string.mcp_own_note))
            Lead(page.tail, Modifier.padding(top = 8.dp))
            if (page.writes.isNotEmpty()) {
                SectionLabel(stringResource(R.string.mcp_writes))
                page.writes.forEach { one ->
                    RowItem(one.name, sub = one.path, lead = { ToolIco(Tool.Program(one.program), 20.dp) }) {
                        TextLink(stringResource(R.string.mcp_stop_writing), enabled = live) { desk.stopWriting(one.program) }
                    }
                }
            }
            Spacer(Modifier.height(18.dp))
        }
    }
    own?.let { (host, one) ->
        val (desk, live) = host.desk to host.live
        Sheet({ own = null }, one.name, scroll = true) {
            SheetText(one.by)
            Mono(one.at)
            if (one.paths.isNotEmpty()) SheetText(one.paths, kuai.dim)
            // Kuai 里已有同名的：并过去
            if (one.adopt.isNotEmpty() && live) MenuRow(R.drawable.ic_wrench, one.adopt) {
                own = null
                if (one.twin.isEmpty()) onAdopt(host, one.key) else desk.takeOver(one.twin, one.program)
            }
            if (one.drop.isNotEmpty() && live) MenuRow(R.drawable.ic_trash, one.drop, danger = true) {
                own = null
                desk.drop(one)
            }
        }
    }
}

/** 清单的一行：状态写在名称下面，右边是在用它的几家程序；待确认的是「确认…」。[other] 是别的主机上的。 */
@Composable
private fun McpLine(desk: McpDesk, row: McpRow, other: McpElse?, live: Boolean, onAct: () -> Unit, onClick: () -> Unit) {
    RowItem(
        row.name,
        sub = listOf(if (row.back.isEmpty()) row.state.text else stringResource(R.string.mcp_back), other?.usable.orEmpty(), row.range).filled(),
        subColor = if (row.back.isEmpty()) toneColor(row.state.tone) else kuai.wait,
        subLead = if (row.state.tone == McpTone.BUSY) ({ Sticks(14.dp) }) else null,
        lead = { MarkTile(row.mark) },
        beside = when {
            row.plugin.isNotEmpty() -> ({ McpChip(stringResource(R.string.mcp_by_plugin)) })
            row.only.isNotEmpty() -> ({ McpChip(row.only) })
            row.stay.isNotEmpty() -> ({ McpChip(stringResource(R.string.mcp_stay)) })
            else -> null
        },
        onClick = onClick,
    ) {
        if (row.asked) {
            TextLink(actText(desk, row.state), enabled = live, onClick = onAct)
        } else {
            val used = row.seats.filter { it.look == McpLook.ON || it.look == McpLook.OWN }
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                used.forEach { ToolIco(Tool.Program(it.id), 15.dp) }
            }
        }
    }
}

/** 命令、网址：等宽的一块。 */
@Composable
internal fun Mono(text: String) {
    Text(
        text,
        color = kuai.fg,
        fontSize = 14.sp,
        lineHeight = 21.sp,
        fontFamily = FontFamily.Monospace,
        modifier = Modifier.padding(horizontal = EDGE, vertical = 4.dp).fillMaxWidth().field().padding(horizontal = 14.dp, vertical = 11.dp),
    )
}

// ---------------- 单个服务 ----------------

@Composable
private fun McpOnePage(
    at: HostDesk<McpDesk>,
    desks: List<HostDesk<McpDesk>>,
    id: String,
    act: (McpRow) -> Unit,
    onRenew: (String) -> Unit,
    onEdit: (McpDraft?) -> Unit,
    onLogin: (McpRow, List<HostDesk<McpDesk>>) -> Unit,
    onPlugins: () -> Unit,
    onBack: () -> Unit,
) {
    BackHandler(onBack = onBack)
    val p = kuai
    val (desk, live) = at.desk to at.live
    val board = desk.board
    val one = remember(board, desk.checking, id) { board?.let { mcpOne(it, id, desk.checking, zoneMinutes()) } }
    var menu by remember { mutableStateOf(false) }
    var ranging by remember { mutableStateOf(false) }
    var tools by remember { mutableStateOf(false) }
    val scroll = rememberScrollState()
    // 删掉了（这里、别处）：回清单
    LaunchedEffect(board, one) { if (board != null && one == null) onBack() }
    LaunchedEffect(desk.error) { if (desk.error != null) scroll.animateScrollTo(0) }
    val row = one?.row
    val mine = row != null && row.plugin.isEmpty() && !row.asked
    // 几台主机的：登录、重试在「主机」里，一台一行
    val many = desks.size > 1 && row?.everywhere == true
    val spots = spotsOf(desks)
    val hosts = remember(id, spots, many) { if (many) mcpHosts(id, spots) else null }
    // 这一页开着：连着、还没检查过的各台检查一次
    val probed = remember(id) { HashSet<String>() }
    LaunchedEffect(hosts?.unchecked) {
        hosts?.unchecked?.forEachIndexed { nth, fresh -> if (fresh && probed.add(desks[nth].id)) desks[nth].desk.check(listOf(id)) }
    }
    val busy = row?.state?.tone == McpTone.BUSY || many && desks.any { id in it.desk.checking }
    val check = {
        if (many) desks.forEach { one -> if (one.live && id in one.desk.board?.let { mcpCheckable(it) }.orEmpty()) one.desk.check(listOf(id)) } else desk.check(listOf(id))
    }
    Page(head = {
        TopBar(row?.name.orEmpty(), onBack, sub = one?.note, trail = if (row == null || row.asked || !live) null else ({
            BarButton(R.drawable.ic_refresh_cw, stringResource(R.string.mcp_check), busy = busy) { check() }
            if (mine) BarButton(R.drawable.ic_ellipsis, stringResource(R.string.more)) { menu = true }
        }))
    }) { pad ->
        Rolling(pad, scroll) {
            if (many) desks.forEach { ErrorLine(it.desk.error) } else ErrorLine(desk.error)
            if (one == null || row == null) {
                if (desk.error == null && live) Waiting(stringResource(R.string.reading))
                return@Rolling
            }
            val below = many && (row.state.act == McpAct.LOGIN || row.state.act == McpAct.RETRY)
            if (row.state.strip.isNotEmpty() && !below) {
                val bad = row.state.tone == McpTone.BAD
                Notice(if (bad) R.drawable.ic_circle_x else R.drawable.ic_triangle_alert, row.state.strip, if (bad) p.bad else p.wait) {
                    val text = actText(desk, row.state)
                    if (text.isNotEmpty()) TextLink(text, enabled = live) { act(row) }
                }
            }
            if (row.back.isNotEmpty()) {
                Notice(R.drawable.ic_triangle_alert, row.back, p.wait)
                Btns(Modifier.padding(bottom = 10.dp)) {
                    Btn(stringResource(R.string.mcp_back_drop), Modifier.weight(1f), enabled = live) { desk.change { desk.core.mcpMend(desk.host, id, false) } }
                    Btn(stringResource(R.string.mcp_back_stay), Modifier.weight(1f), Kind.MAIN, enabled = live) { desk.change { desk.core.mcpMend(desk.host, id, true) } }
                }
            }
            SectionLabel(stringResource(R.string.connection), first = true)
            if (row.stay.isNotEmpty()) Field(stringResource(R.string.mcp_config), row.stay, mono = true, note = stringResource(R.string.mcp_stay_note))
            when {
                row.plugin.isNotEmpty() -> Field(stringResource(R.string.mcp_from), row.at)
                else -> Field(stringResource(if (one.cmd) R.string.mcp_command else R.string.mcp_url), row.at, mono = true, note = one.transport.takeIf { it == "SSE" })
            }
            if (one.version.isNotEmpty()) {
                RowItem(stringResource(R.string.version), sub = one.version) {
                    if (one.fresh) TextLink(stringResource(R.string.mcp_update), enabled = live) { onRenew(id) }
                }
            }
            one.vars.forEach { value ->
                val open = value.secret && mine && live && row.stay.isEmpty()
                RowItem(
                    value.name,
                    sub = value.shown,
                    subColor = if (value.missing) p.wait else null,
                    onClick = if (open) ({ onEdit(mcpDraftEdit(desk.board.orEmpty(), id)) }) else null,
                ) { if (open) Tail(stringResource(if (value.missing) R.string.mcp_fill else R.string.mcp_change)) }
            }
            if (hosts != null) {
                // 几台都要登录的一次点完
                val all = hosts.logins.map { desks[it.toInt()] }.filter { desk.core.canMcpLogin(it.desk.host) }
                val trail = @Composable { TextLink(stringResource(R.string.mcp_login_all)) { onLogin(row, all) } }
                SectionLabel(stringResource(R.string.hosts), trail = trail.takeIf { all.size > 1 })
                desks.zip(hosts.list).forEach { (host, line) -> key(host.id) { HostLine(host, line, id) { onLogin(row, listOf(host)) } } }
            } else if (one.signed.isNotEmpty()) {
                RowItem(stringResource(R.string.sign_in_state), sub = one.signed, subColor = if (one.expired) p.wait else null) {
                    when {
                        !desk.core.canMcpLogin(desk.host) -> {}
                        desk.leaving -> Sticks(20.dp)
                        one.expired -> TextLink(stringResource(R.string.mcp_login_ellipsis), enabled = live) { onLogin(row, listOf(at)) }
                        else -> TextLink(stringResource(R.string.mcp_logout), enabled = live) { desk.logout(id) }
                    }
                }
            }
            if (!row.asked) {
                SectionLabel(stringResource(R.string.mcp_programs))
                row.seats.forEach { seat -> SeatLine(seat, live) { desk.flip(id, seat) } }
                Spacer(Modifier.height(18.dp))
                val range = remember(board, one.only) { mcpRange(board.orEmpty(), one.only) }
                ValueRow(stringResource(R.string.mcp_range), range.text, onClick = if (live) ({ ranging = true }) else null)
            }
            if (one.tools.isNotEmpty()) ValueRow(stringResource(R.string.mcp_tools), one.tools.size.toString()) { tools = true }
            if (row.plugin.isNotEmpty()) RowItem(stringResource(R.string.manage_plugins), icon = R.drawable.ic_package, onClick = onPlugins)
            Spacer(Modifier.height(18.dp))
        }
    }
    if (one == null || row == null) return
    if (menu) {
        Sheet({ menu = false }, row.name) {
            if (row.stay.isEmpty()) MenuRow(R.drawable.ic_pen, stringResource(R.string.edit_ellipsis)) {
                menu = false
                onEdit(mcpDraftEdit(desk.board.orEmpty(), id))
            }
            MenuRow(R.drawable.ic_trash, stringResource(R.string.delete_ellipsis), danger = true) {
                menu = false
                desk.remove(id)
            }
        }
    }
    if (ranging) RangeSheet(desk, id, one, live) { ranging = false }
    if (tools) {
        Sheet({ tools = false }, stringResource(R.string.mcp_tools), scroll = true) {
            one.tools.forEach { Text(it, color = p.fg, fontSize = 14.sp, lineHeight = 21.sp, fontFamily = FontFamily.Monospace, modifier = Modifier.padding(horizontal = EDGE, vertical = 5.dp)) }
        }
    }
}

/** 「主机」的一行：登录、重试、退出登录都在那台上做。 */
@Composable
private fun HostLine(host: HostDesk<McpDesk>, line: McpHost, id: String, onLogin: () -> Unit) {
    val desk = host.desk
    val able = host.live && desk.core.canMcpLogin(desk.host)
    RowItem(
        line.name,
        sub = listOf(line.text, line.note).filled(),
        subLines = 3,
        subColor = toneColor(line.tone),
        subLead = if (line.tone == McpTone.BUSY) ({ Sticks(14.dp) }) else null,
    ) {
        when {
            line.act == McpAct.LOGIN -> if (able) TextLink(stringResource(R.string.mcp_login_ellipsis), onClick = onLogin)
            line.act == McpAct.RETRY -> TextLink(stringResource(R.string.retry)) { desk.check(listOf(id)) }
            desk.leaving -> Sticks(20.dp)
            line.signed && able -> TextLink(stringResource(R.string.mcp_logout)) { desk.logout(id) }
        }
    }
}

/** 一家程序：开关；用着它自己配的，换成「移到 Kuai…」。 */
@Composable
private fun SeatLine(seat: McpSeat, live: Boolean, onFlip: () -> Unit) {
    val stuck = seat.look == McpLook.ABSENT || seat.look == McpLook.UNSUPPORTED
    val used = seat.look == McpLook.ON || seat.look == McpLook.OWN
    val logo = @Composable { ToolIco(Tool.Program(seat.id), 20.dp, faint = !used) }
    if (seat.look == McpLook.OWN) {
        return RowItem(seat.name, sub = seat.note, subLines = 2, lead = logo) {
            if (seat.movable) TextLink(stringResource(R.string.mcp_take), enabled = live, onClick = onFlip)
        }
    }
    SwitchRow(seat.name, seat.on && seat.look != McpLook.AGREE, sub = seat.note.ifEmpty { null }, lead = logo, enabled = live && !stuck) { onFlip() }
}

/** 选着哪几个项目；[keys] 是空的：所有项目。 */
private class Only(val keys: List<String>?)

/** 使用范围：改了就存。选了「仅所选项目」还一个没勾时先不存。 */
@Composable
private fun RangeSheet(desk: McpDesk, id: String, one: McpOne, live: Boolean, onDismiss: () -> Unit) {
    val p = kuai
    // 点了、主机还没回的：接着点的照它算。选着「仅所选项目」、还一个没勾的也在这里
    var put by remember { mutableStateOf<Only?>(null) }
    // 换回「所有项目」以前选着的：再换回来照旧
    var last by remember { mutableStateOf<List<String>>(emptyList()) }
    val now = put
    val only = if (now != null) now.keys else one.only
    val range = remember(desk.board, only) { mcpRange(desk.board.orEmpty(), only) }
    fun save(next: List<String>?) {
        put = Only(next)
        if (next?.isEmpty() == true) return
        desk.change { desk.core.mcpSetRange(desk.host, id, next) }
    }
    // 主机回的是最后点的那样了，或者没成：照主机上的画
    LaunchedEffect(one.only) { if (put?.keys == one.only) put = null }
    LaunchedEffect(desk.error) { if (desk.error != null) put = null }
    Sheet(onDismiss, stringResource(R.string.mcp_range), scroll = true, steady = true) {
        Segments(
            listOf(stringResource(R.string.mcp_range_all), stringResource(R.string.mcp_range_some)),
            if (range.some) 1 else 0,
            Modifier.padding(horizontal = EDGE, vertical = 6.dp).fillMaxWidth(),
            enabled = { live },
        ) { at ->
            if ((at == 1) == range.some) return@Segments
            if (at == 0) {
                last = only.orEmpty()
                // 一个没勾的没存过，主机上本来就是所有项目
                if (one.only == null && only.isNullOrEmpty()) put = null else save(null)
            } else {
                save(last)
            }
        }
        ErrorLine(desk.error)
        if (range.empty) Lead(range.text, Modifier.padding(top = 6.dp), p.wait)
        if (!range.some) return@Sheet
        val chosen = only.orEmpty()
        val offer = remember(desk.board, chosen) { desk.core.mcpProjects(desk.host, desk.board.orEmpty(), chosen) }
        ItemPick(offer, chosen, hint = stringResource(R.string.mcp_range_filter), enabled = live) { save(it) }
        Lead(range.tail, Modifier.padding(top = 8.dp))
    }
}
