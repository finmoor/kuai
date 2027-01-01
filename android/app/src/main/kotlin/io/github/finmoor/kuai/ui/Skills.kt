package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.skillAllow
import io.github.finmoor.kuai.core.skillDropping
import io.github.finmoor.kuai.core.skillOne
import io.github.finmoor.kuai.core.skillPage
import io.github.finmoor.kuai.core.skillThere
import io.github.finmoor.kuai.front.SkillAct
import io.github.finmoor.kuai.front.SkillAllow
import io.github.finmoor.kuai.front.SkillAsk
import io.github.finmoor.kuai.front.SkillGroup
import io.github.finmoor.kuai.front.SkillLook
import io.github.finmoor.kuai.front.SkillOwn
import io.github.finmoor.kuai.front.SkillRow
import io.github.finmoor.kuai.front.SkillSeat
import io.github.finmoor.kuai.front.Tool
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

// 主机页 →「技能」（同电脑版「管理此主机」的那一页）：内容只有一份，各程序目录里是指向它的链接。清单、单个技能在这里，添加、
// 看内容、更新、确认在 SkillAdd.kt，接管、停止管理在 SkillOwn.kt。写什么字、点了是什么都由核心定（fr_front::skills），这里只画、只调接口。

/** 一个要确认的：[run] 是点了确认以后。 */
internal class SkillAsked(val ask: SkillAsk, val danger: Boolean = false, val run: () -> Unit)

/** 要更新的一个：[changed] 是本地改过的几处，[findings] 是主机回的要留意的（空的是还没问）。 */
internal class SkillFresh(val name: String, val changed: List<String>, val findings: String)

/** 看哪个的哪个文件；[fetched] 不空的是没装的，[path] 不空的是各程序自有的。 */
internal class SkillPeek(val name: String, val file: String = "", val fetched: String = "", val path: String = "")

/** 点不动的：没装，内容就在它的目录里。 */
internal val SkillLook.stuck get() = this == SkillLook.ABSENT || this == SkillLook.FIXED

/** 主机上的清单，几页共用。改动都回改完以后的那一份，整个换掉；没成的写原因，再读一遍。 */
@Stable
internal class SkillDesk(val core: Core, val host: String, private val scope: CoroutineScope) {
    /** 主机回的那一份（核心认的 JSON）；没读到过是空的 */
    var shelf by mutableStateOf<String?>(null)
        private set
    var error by mutableStateOf<String?>(null)
    /** 正在问有没有新版 */
    var checking by mutableStateOf(false)
        private set
    /** 正在更新哪几个 */
    var updating by mutableStateOf<List<String>>(emptyList())
        private set
    var asked by mutableStateOf<SkillAsked?>(null)
    /** 开着更新的那一页 */
    var fresh by mutableStateOf<SkillFresh?>(null)
    /** 链接被人动过、问怎么办的：技能、程序 */
    var mending by mutableStateOf<Pair<String, String>?>(null)

    /** 改动一个一个来：后点的不会先到 */
    private val order = Mutex()

    suspend fun load() = call { core.skillsList(host) }.fold({ put(it) }, { error = it.reason() })

    fun put(after: String) {
        shelf = after
        error = null
    }

    private suspend fun tried(block: () -> String): Boolean = call(block).fold({
        put(it)
        true
    }, { why ->
        call { core.skillsList(host) }.onSuccess { shelf = it }
        error = why.reason()
        false
    })

    /** 让主机做一个改动，做成了接着 [then]。 */
    fun change(then: () -> Unit = {}, block: () -> String) {
        error = null
        scope.launch { if (order.withLock { tried(block) }) then() }
    }

    /** 有没有新版：要连网，不排在改动里。[names] 空着是全部。 */
    fun check(names: List<String>) {
        if (checking) return
        checking = true
        error = null
        scope.launch {
            tried { core.skillsCheck(host, names) }
            checking = false
        }
    }

    /** 开关说的反过来；链接被人动过的先问怎么办。 */
    fun flip(name: String, seat: SkillSeat) {
        if (seat.look == SkillLook.LOST) mending = name to seat.id else change { core.skillsSwitch(host, name, seat.id, !seat.on) }
    }

    /** 整组开、关一家：有没开的先都开。 */
    fun flipAll(group: SkillGroup, seat: SkillSeat) {
        val on = !seat.on || seat.note.isNotEmpty()
        val names = group.rows.filter { row -> row.seats.any { it.id == seat.id && it.on != on && !it.look.stuck } }.map { it.name }
        if (names.isNotEmpty()) change { names.map { core.skillsSwitch(host, it, seat.id, on) }.last() }
    }

    /** 来源里新增的技能自动加入、不再自动加入。 */
    fun join(source: String, auto: Boolean) = change {
        core.sourceJoin(host, source, auto)
        core.skillsList(host)
    }

    /** 自动加入的看过了。这一回还标着「新增」，下回没有。 */
    suspend fun seen() {
        if (shelf.orEmpty().contains("\"fresh\":true")) call { core.skillsSeen(host, emptyList()) }
    }

    /** 更新一个。改过的先选哪些换成新的；没改过的直接更新，有要留意的几处再问。 */
    fun update(name: String) {
        if (name in updating) return
        val changed = skillOne(shelf.orEmpty(), name)?.changed.orEmpty()
        if (changed.isNotEmpty()) {
            fresh = SkillFresh(name, changed, "")
            return
        }
        updating = updating + name
        error = null
        scope.launch {
            tried {
                val got = core.skillsUpdate(host, name, emptyList(), false)
                if (got.findings.isNotEmpty()) fresh = SkillFresh(name, changed, got.findings)
                got.shelf
            }
            updating = updating - name
        }
    }

    /** 去掉各程序自有的一行；链接失效的不用问。 */
    fun drop(own: SkillOwn) {
        val run = { change { core.skillsDrop(host, own.paths) } }
        if (own.dead) return run()
        val ask = skillDropping(shelf.orEmpty(), own.paths) ?: return
        asked = SkillAsked(ask, danger = true, run)
    }

    fun remove(name: String) {
        val seen = shelf.orEmpty()
        scope.launch {
            val ask = call { core.skillsRemoval(host, seen, name) }.getOrNull() ?: return@launch
            asked = SkillAsked(ask, danger = true) { change { core.skillsRemove(host, name) } }
        }
    }
}

/** `live`：连着。 */
@Composable
fun SkillsScreen(core: Core, host: String, live: Boolean, onBack: () -> Unit) {
    val scope = rememberCoroutineScope()
    val desks = rememberDesks(host, core::canSkills, { SkillDesk(core, it, scope) }) { it.load() }
    // 开着哪一页：空的是清单，`add`、它里面的 `add/sources`，`s/<名称>` 是单个技能
    var at by rememberSaveable { mutableStateOf("") }
    // 开着的那一页是哪台上的；共用的都在电脑上看
    var on by rememberSaveable { mutableStateOf(host) }
    val main = desks.first()
    val now = desks.firstOrNull { it.id == on } ?: main
    val desk = now.desk
    // 添加页写着的、取回来的：看完内容回来还在
    val adding = remember(at.startsWith("add")) { SkillAdding(SourceShelf(core, host, mcp = false, scope)) }
    var allowing by remember { mutableStateOf<SkillAllow?>(null) }
    var peek by remember { mutableStateOf<SkillPeek?>(null) }
    var changes by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(main, main.desk.shelf == null) { if (main.desk.shelf != null) main.desk.seen() }
    val scroll = rememberScrollState()
    fun act(row: SkillRow, one: HostDesk<SkillDesk> = now) {
        on = one.id
        val desk = one.desk
        when (row.act) {
            SkillAct.ALLOW -> allowing = skillAllow(desk.shelf.orEmpty(), row.name)
            SkillAct.UPDATE -> desk.update(row.name)
            SkillAct.CHANGES -> changes = row.name
            SkillAct.MEND -> desk.mending = row.name to row.program
            SkillAct.NONE -> {}
        }
    }
    val (seeing, seen) = peek to changes
    val (fresh, allow) = desk.fresh to allowing
    when {
        seeing != null -> SkillTextPage(desk, seeing, now.live) { peek = null }
        seen != null -> SkillChangesPage(desk, seen, now.live) { changes = null }
        fresh != null -> SkillUpdatePage(desk, fresh, now.live) { desk.fresh = null }
        allow != null -> SkillAllowPage(desk, allow, now.live) { allowing = null }
        at == "add" -> SkillAddPage(desk, adding, live, onPeek = { peek = it }, onSources = { at = "add/sources" }) { at = "" }
        at == "add/sources" -> SourcesScreen(core, host, live) { at = "add" }
        at.startsWith("s/") -> SkillOnePage(
            desk,
            at.removePrefix("s/"),
            now.live,
            { act(it) },
            onPeek = { peek = it },
            onChanges = { changes = it },
        ) { at = "" }
        else -> {
            BackHandler(onBack = onBack)
            val open = { one: HostDesk<SkillDesk>, page: String ->
                on = one.id
                at = page
            }
            SkillList(desks, { one, row -> act(row, one) }, scroll, open, onPeek = { one, it ->
                on = one.id
                peek = it
            }, onBack)
        }
    }
    desk.mending?.let { (name, program) -> SkillMendSheet(desk, name, program, now.live) { desk.mending = null } }
    desks.forEach { host ->
        val desk = host.desk
        desk.asked?.let { one ->
            Confirm(one.ask.title, one.ask.body, one.ask.action, danger = one.danger, onDismiss = { desk.asked = null }) {
                desk.asked = null
                one.run()
            }
        }
    }
}

// ---------------- 清单 ----------------

@Composable
private fun SkillList(
    desks: List<HostDesk<SkillDesk>>,
    act: (HostDesk<SkillDesk>, SkillRow) -> Unit,
    scroll: ScrollState,
    onOpen: (HostDesk<SkillDesk>, String) -> Unit,
    onPeek: (HostDesk<SkillDesk>, SkillPeek) -> Unit,
    onBack: () -> Unit,
) {
    val main = desks.first()
    val (desk, live) = main.desk to main.live
    val page = remember(desk.shelf) { desk.shelf?.let { skillPage(it) } }
    // 开着的弹层：各程序自有的哪一行、正在接管的、哪个来源的那一组，和是哪台上的
    var own by remember { mutableStateOf<Pair<HostDesk<SkillDesk>, SkillOwn>?>(null) }
    var adopting by remember { mutableStateOf<Pair<HostDesk<SkillDesk>, SkillOwn>?>(null) }
    var group by remember { mutableStateOf<Pair<HostDesk<SkillDesk>, String>?>(null) }
    LaunchedEffect(desk.error) { if (desk.error != null) scroll.animateScrollTo(0) }
    Page(head = {
        TopBar(stringResource(R.string.skills), onBack, trail = if (page == null || !live) null else ({
            BarButton(R.drawable.ic_refresh_cw, stringResource(R.string.check_updates), busy = desk.checking) { desk.check(emptyList()) }
            BarButton(R.drawable.ic_plus, stringResource(R.string.skill_add)) { onOpen(main, "add") }
        }))
    }) { pad ->
        Rolling(pad, scroll) {
            Lead(stringResource(R.string.skill_sub))
            ErrorLine(desk.error)
            if (page == null) {
                if (desk.error == null && live) Waiting(stringResource(R.string.reading))
                return@Rolling
            }
            if (page.rows.isEmpty() && page.groups.isEmpty()) Lead(stringResource(R.string.skill_none))
            desks.forEach { host ->
                // 别的主机上只有那台能用的，接在后面
                val there = if (host == main) page else remember(host.desk.shelf, host.name) { host.desk.shelf?.let { skillThere(it, host.name) } }
                val line = @Composable { row: SkillRow, inside: Boolean ->
                    SkillLine(row, row.name in host.desk.updating, host.live, { act(host, row) }, inside) { onOpen(host, "s/${row.name}") }
                }
                there?.rows?.forEach { row -> line(row, false) }
                there?.groups?.forEach { one ->
                    SectionLabel(one.title, note = listOf(one.rows.size.toString(), if (host == main) "" else one.note).filled(), trail = {
                        BarButton(R.drawable.ic_ellipsis, stringResource(R.string.more)) { group = host to one.id }
                    })
                    one.rows.forEach { row -> line(row, true) }
                }
            }
            var owns = false
            ByHost(desks, stringResource(R.string.skill_own), stringResource(R.string.skill_own_none)) { host ->
                val mine = remember(host.desk.shelf) { host.desk.shelf?.let { skillPage(it) } } ?: return@ByHost null
                owns = owns || mine.own.isNotEmpty()
                HostPart(mine.ownCount.toInt()) {
                    if (host != main) ErrorLine(host.desk.error)
                    mine.own.forEach { one -> OwnLine(one, host.live, { host.desk.drop(one) }) { own = host to one } }
                }
            }
            if (owns) Lead(stringResource(R.string.mcp_own_note))
            if (page.cost.isNotEmpty()) {
                SectionLabel(stringResource(R.string.skill_cost))
                Lead(page.cost)
            }
            Spacer(Modifier.height(18.dp))
        }
    }
    own?.let { (host, one) ->
        SkillOwnSheet(host.desk, one, host.live, onAdopt = { adopting = host to one }, onPeek = { onPeek(host, it) }) { own = null }
    }
    adopting?.let { (host, one) -> SkillAdoptSheet(host.desk, one, host.live) { adopting = null } }
    group?.let { (host, id) ->
        val one = host.desk.shelf?.let { skillPage(it) }?.groups?.firstOrNull { it.id == id } ?: return@let
        SkillGroupSheet(host.desk, one, host.live) { group = null }
    }
}

/** 清单的一行：名称下面是状态，平常的写说明；右边是在用它的几家程序，有要做的换成按钮。[inside]：在来源的那一组里，不再写从
 * 哪来。 */
@Composable
private fun SkillLine(row: SkillRow, busy: Boolean, live: Boolean, onAct: () -> Unit, inside: Boolean = false, onClick: () -> Unit) {
    RowItem(
        row.name,
        sub = row.state.ifEmpty { row.about },
        subLines = 2,
        subColor = if (row.warn) kuai.wait else null,
        lead = { MarkTile(row.mark) },
        whole = true,
        beside = {
            val room = Modifier.weight(1f, fill = false).padding(start = 8.dp)
            row.tags.forEach { McpChip(it) }
            if (!inside) Text(row.from, color = kuai.dim, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.MiddleEllipsis, modifier = room)
        },
        onClick = onClick,
    ) {
        when {
            busy -> Sticks(20.dp)
            row.label.isNotEmpty() -> TextLink(row.label, enabled = live, onClick = onAct)
            else -> Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                val used = row.seats.filter { it.look == SkillLook.ON || it.look == SkillLook.FIXED || it.look == SkillLook.SHARED }
                used.forEach { ToolIco(Tool.Program(it.id), 15.dp, faint = it.look == SkillLook.SHARED) }
            }
        }
    }
}

// ---------------- 单个技能 ----------------

@Composable
private fun SkillOnePage(
    desk: SkillDesk,
    name: String,
    live: Boolean,
    act: (SkillRow) -> Unit,
    onPeek: (SkillPeek) -> Unit,
    onChanges: (String) -> Unit,
    onBack: () -> Unit,
) {
    BackHandler(onBack = onBack)
    val p = kuai
    val context = LocalContext.current
    val shelf = desk.shelf
    val one = remember(shelf, name) { shelf?.let { skillOne(it, name) } }
    var menu by remember { mutableStateOf(false) }
    val scroll = rememberScrollState()
    // 删掉了（这里、别处）：回清单
    LaunchedEffect(shelf, one) { if (shelf != null && one == null) onBack() }
    LaunchedEffect(desk.error) { if (desk.error != null) scroll.animateScrollTo(0) }
    val row = one?.row
    Page(
        head = {
            TopBar(name, onBack, trail = if (one == null || row == null || !live) null else ({
                if (one.updatable && !row.asked) {
                    BarButton(R.drawable.ic_refresh_cw, stringResource(R.string.check_updates), busy = desk.checking) { desk.check(listOf(name)) }
                }
                if (one.removable) BarButton(R.drawable.ic_ellipsis, stringResource(R.string.more)) { menu = true }
            }))
        },
        foot = if (one == null || one.update.isEmpty()) null else ({
            Btn(one.update, kind = Kind.MAIN, wide = true, enabled = live, busy = name in desk.updating) { desk.update(name) }
        }),
    ) { pad ->
        Rolling(pad, scroll) {
            ErrorLine(desk.error)
            if (one == null || row == null) {
                if (desk.error == null && live) Waiting(stringResource(R.string.reading))
                return@Rolling
            }
            one.strips.forEach { text ->
                Notice(if (row.asked) R.drawable.ic_shield_alert else R.drawable.ic_triangle_alert, text, p.wait) {
                    if (row.asked) TextLink(row.label, enabled = live) { act(row) }
                }
            }
            if (row.act == SkillAct.MEND) Notice(R.drawable.ic_triangle_alert, row.state, p.wait) { TextLink(row.label, enabled = live) { act(row) } }
            if (row.about.isNotEmpty()) Lead(row.about)
            RowItem(
                stringResource(R.string.mcp_from),
                sub = row.from,
                subLines = 2,
                onClick = if (one.site.isEmpty()) null else ({ openUrl(context, one.site) }),
            ) { if (one.site.isNotEmpty()) Ico(R.drawable.ic_external_link, p.mute, 18.dp) }
            if (one.version.isNotEmpty()) Field(stringResource(R.string.version), one.version)
            if (one.changed.isNotEmpty()) {
                RowItem(stringResource(R.string.skill_changed), sub = one.changed.joinToString("\n"), subLines = 5) {
                    TextLink(stringResource(R.string.skill_changes), enabled = live) { onChanges(name) }
                }
            }
            ValueRow(stringResource(R.string.skill_contents), "", onClick = if (live) ({ onPeek(SkillPeek(name)) }) else null)
            if (!row.asked) {
                SectionLabel(stringResource(R.string.skill_programs))
                row.seats.forEach { seat ->
                    val used = seat.look == SkillLook.ON || seat.look == SkillLook.FIXED
                    SwitchRow(
                        seat.name,
                        seat.on,
                        sub = seat.note.ifEmpty { null },
                        lead = { ToolIco(Tool.Program(seat.id), 20.dp, faint = !used) },
                        enabled = live && !seat.look.stuck,
                    ) { desk.flip(name, seat) }
                }
            }
            Spacer(Modifier.height(18.dp))
        }
    }
    if (menu) {
        // 留在原处的是「停止管理…」
        var cut by remember { mutableStateOf("") }
        LaunchedEffect(name) {
            cut = call { desk.core.skillsRemoval(desk.host, desk.shelf.orEmpty(), name) }.getOrNull()?.action.orEmpty()
            if (cut.isEmpty()) menu = false
        }
        if (cut.isNotEmpty()) Sheet({ menu = false }, name) {
            MenuRow(R.drawable.ic_trash, "$cut…", danger = true) {
                menu = false
                desk.remove(name)
            }
        }
    }
}
