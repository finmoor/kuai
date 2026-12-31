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
import io.github.finmoor.kuai.core.skillAdoption
import io.github.finmoor.kuai.core.skillAllow
import io.github.finmoor.kuai.core.skillOne
import io.github.finmoor.kuai.core.skillPage
import io.github.finmoor.kuai.front.SkillAct
import io.github.finmoor.kuai.front.SkillAllow
import io.github.finmoor.kuai.front.SkillAsk
import io.github.finmoor.kuai.front.SkillLook
import io.github.finmoor.kuai.front.SkillOwn
import io.github.finmoor.kuai.front.SkillRow
import io.github.finmoor.kuai.front.SkillSeat
import io.github.finmoor.kuai.front.Tool
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

// 主机页 →「技能」（同电脑版「管理此主机」的那一页）：由 Kuai 存一份、放进各程序目录的技能。清单、单个技能在这里，添加、看
// 内容、更新、确认在 SkillAdd.kt。写什么字、点了是什么都由核心定（fr_front::skills），这里只画、只调接口。

/** 一个要确认的：[run] 是点了确认以后。 */
internal class SkillAsked(val ask: SkillAsk, val danger: Boolean = false, val run: () -> Unit)

/** 要更新的一个：[changed] 是本地改过的几处，[findings] 是主机回的要留意的（空的是还没问）。 */
internal class SkillFresh(val name: String, val changed: List<String>, val findings: String)

/** 看哪个的哪个文件；[fetched] 不空的是没装的。 */
internal class SkillPeek(val name: String, val file: String = "", val fetched: String = "")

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

    /** 开关说的反过来。 */
    fun flip(name: String, seat: SkillSeat) = change { core.skillsSwitch(host, name, seat.id, !seat.on) }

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

    fun adopt(path: String) {
        val ask = skillAdoption(shelf.orEmpty(), path) ?: return
        asked = SkillAsked(ask) { change { core.skillsAdopt(host, path) } }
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
    val desk = remember(core, host) { SkillDesk(core, host, scope) }
    // 开着哪一页：空的是清单，`add`、它里面的 `add/sources`，`s/<名称>` 是单个技能
    var at by rememberSaveable { mutableStateOf("") }
    // 添加页写着的、取回来的：看完内容回来还在
    val adding = remember(at.startsWith("add")) { SkillAdding(SourceShelf(core, host, mcp = false, scope)) }
    var allowing by remember { mutableStateOf<SkillAllow?>(null) }
    var peek by remember { mutableStateOf<SkillPeek?>(null) }
    var changes by remember { mutableStateOf<String?>(null) }
    // 别的主机上改的同步过来、会话里加的：重读
    val turn = syncTurn(host)
    LaunchedEffect(desk, live, turn) { if (live) desk.load() }
    val scroll = rememberScrollState()
    fun act(row: SkillRow) {
        when (row.act) {
            SkillAct.ALLOW -> allowing = skillAllow(desk.shelf.orEmpty(), row.name)
            SkillAct.UPDATE -> desk.update(row.name)
            SkillAct.CHANGES -> changes = row.name
            SkillAct.NONE -> {}
        }
    }
    val (seeing, seen) = peek to changes
    val (fresh, allow) = desk.fresh to allowing
    when {
        seeing != null -> SkillTextPage(desk, seeing, live) { peek = null }
        seen != null -> SkillChangesPage(desk, seen, live) { changes = null }
        fresh != null -> SkillUpdatePage(desk, fresh, live) { desk.fresh = null }
        allow != null -> SkillAllowPage(desk, allow, live) { allowing = null }
        at == "add" -> SkillAddPage(desk, adding, live, onPeek = { peek = it }, onSources = { at = "add/sources" }) { at = "" }
        at == "add/sources" -> SourcesScreen(core, host, live) { at = "add" }
        at.startsWith("s/") -> SkillOnePage(
            desk,
            at.removePrefix("s/"),
            live,
            ::act,
            onPeek = { peek = it },
            onChanges = { changes = it },
        ) { at = "" }
        else -> {
            BackHandler(onBack = onBack)
            SkillList(desk, live, ::act, scroll, onOpen = { at = it }, onBack)
        }
    }
    desk.asked?.let { one ->
        Confirm(one.ask.title, one.ask.body, one.ask.action, danger = one.danger, onDismiss = { desk.asked = null }) {
            desk.asked = null
            one.run()
        }
    }
}

// ---------------- 清单 ----------------

@Composable
private fun SkillList(
    desk: SkillDesk,
    live: Boolean,
    act: (SkillRow) -> Unit,
    scroll: ScrollState,
    onOpen: (String) -> Unit,
    onBack: () -> Unit,
) {
    val shelf = desk.shelf
    val page = remember(shelf) { shelf?.let { skillPage(it) } }
    var own by remember { mutableStateOf<SkillOwn?>(null) }
    LaunchedEffect(desk.error) { if (desk.error != null) scroll.animateScrollTo(0) }
    Page(head = {
        TopBar(stringResource(R.string.skills), onBack, trail = if (page == null || !live) null else ({
            BarButton(R.drawable.ic_refresh_cw, stringResource(R.string.check_updates), busy = desk.checking) { desk.check(emptyList()) }
            BarButton(R.drawable.ic_plus, stringResource(R.string.skill_add)) { onOpen("add") }
        }))
    }) { pad ->
        Rolling(pad, scroll) {
            Lead(stringResource(R.string.skill_sub))
            ErrorLine(desk.error)
            if (page == null) {
                if (desk.error == null && live) Waiting(stringResource(R.string.reading))
                return@Rolling
            }
            if (page.rows.isEmpty()) Lead(stringResource(R.string.skill_none))
            page.rows.forEach { row -> SkillLine(row, row.name in desk.updating, live, { act(row) }) { onOpen("s/${row.name}") } }
            if (page.own.isNotEmpty()) {
                SectionLabel(stringResource(R.string.skill_own), note = page.own.size.toString())
                page.own.forEach { one ->
                    RowItem(one.name, sub = one.about.ifEmpty { one.path }, lead = { MarkTile(one.mark) }, onClick = { own = one })
                }
            }
            if (page.cost.isNotEmpty()) {
                SectionLabel(stringResource(R.string.skill_cost))
                Lead(page.cost)
            }
            Spacer(Modifier.height(18.dp))
        }
    }
    own?.let { one ->
        Sheet({ own = null }, one.name, scroll = true) {
            if (one.about.isNotEmpty()) SheetText(one.about)
            SheetText(one.by)
            Mono(listOf(one.path, one.link).filled("\n"))
            if (one.movable) {
                Btns {
                    Btn(stringResource(R.string.skill_adopt), Modifier.weight(1f), Kind.MAIN, enabled = live) {
                        own = null
                        desk.adopt(one.path)
                    }
                }
            }
        }
    }
}

/** 清单的一行：名称下面是状态，平常的写说明；右边是在用它的几家程序，有要做的换成按钮。 */
@Composable
private fun SkillLine(row: SkillRow, busy: Boolean, live: Boolean, onAct: () -> Unit, onClick: () -> Unit) {
    RowItem(
        row.name,
        sub = row.state.ifEmpty { row.about },
        subColor = if (row.warn) kuai.wait else null,
        lead = { MarkTile(row.mark) },
        whole = true,
        beside = {
            val room = Modifier.weight(1f, fill = false).padding(start = 8.dp)
            Text(row.from, color = kuai.dim, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.MiddleEllipsis, modifier = room)
        },
        onClick = onClick,
    ) {
        when {
            busy -> Sticks(20.dp)
            row.label.isNotEmpty() -> TextLink(row.label, enabled = live, onClick = onAct)
            else -> Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                val used = row.seats.filter { it.look == SkillLook.ON || it.look == SkillLook.SHARED }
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
                    val gone = seat.look == SkillLook.ABSENT
                    val used = seat.look == SkillLook.ON || seat.look == SkillLook.FIXED
                    SwitchRow(
                        seat.name,
                        seat.on,
                        sub = seat.note.ifEmpty { null },
                        lead = { ToolIco(Tool.Program(seat.id), 20.dp, faint = !used) },
                        enabled = live && !gone,
                    ) { desk.flip(name, seat) }
                }
            }
            Spacer(Modifier.height(18.dp))
        }
    }
    if (menu) {
        Sheet({ menu = false }, name) {
            MenuRow(R.drawable.ic_trash, stringResource(R.string.delete_ellipsis), danger = true) {
                menu = false
                desk.remove(name)
            }
        }
    }
}
