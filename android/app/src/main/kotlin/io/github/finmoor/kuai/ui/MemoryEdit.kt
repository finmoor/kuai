package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.SnapshotStateMap
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.AiPast
import io.github.finmoor.kuai.core.MemShown
import io.github.finmoor.kuai.core.aiOneshotRule
import io.github.finmoor.kuai.core.memBook
import io.github.finmoor.kuai.core.memChosen
import io.github.finmoor.kuai.core.memHome
import io.github.finmoor.kuai.core.memKinds
import io.github.finmoor.kuai.core.memPeers
import io.github.finmoor.kuai.core.memPlaceOf
import io.github.finmoor.kuai.core.memProgress
import io.github.finmoor.kuai.core.memReady
import io.github.finmoor.kuai.core.memSetup
import io.github.finmoor.kuai.core.memSharing
import io.github.finmoor.kuai.core.memStarted
import io.github.finmoor.kuai.core.memTidying
import io.github.finmoor.kuai.core.memTurningOn
import io.github.finmoor.kuai.front.AiNow
import io.github.finmoor.kuai.front.MemDraft
import io.github.finmoor.kuai.front.MemNote
import io.github.finmoor.kuai.front.MemPart
import io.github.finmoor.kuai.front.MemTidied
import io.github.finmoor.kuai.front.MemWay
import io.github.finmoor.kuai.front.PickOffer
import kotlinx.coroutines.launch

// 记忆的几个弹层和页面（清单、一个项目在 Memory.kt）：开启、使用范围、与其他项目共用、整理、选程序和模型，整理结果，新建和编辑。

/** 几种办法里选一个，带着各自的后果。 */
@Composable
private fun MemWays(list: List<MemWay>, now: String, enabled: Boolean, onPick: (String) -> Unit) = list.forEach { one ->
    PickLine(one.title, one.code == now, sub = one.note, subLines = 3, enabled = enabled) { onPick(one.code) }
}

/** 开总开关：使用范围，导不导入 Claude Code 已有的。选了「仅所选项目」的接着选。 */
@Composable
internal fun MemOnSheet(desk: MemDesk, live: Boolean, onDismiss: () -> Unit) {
    val scope = rememberCoroutineScope()
    val view = remember { memTurningOn(desk.shelf.orEmpty()) }
    var range by remember { mutableStateOf(view.ranges.first().code) }
    var take by remember { mutableStateOf(true) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    Sheet({ if (!busy) onDismiss() }, view.title, scroll = true) {
        SheetText(view.lead)
        MemWays(view.ranges, range, !busy) { range = it }
        if (view.`import`.isNotEmpty()) SwitchRow(view.`import`, take, sub = if (take) view.importOn else view.importOff, enabled = !busy) { take = it }
        ErrorLine(error)
        Btns {
            Btn(stringResource(R.string.cancel), Modifier.weight(1f), enabled = !busy, onClick = onDismiss)
            Btn(view.action, Modifier.weight(1f), Kind.MAIN, enabled = live, busy = busy) {
                busy = true
                scope.launch {
                    error = desk.tried { desk.core.memorySwitch(desk.host, true, range, take && view.`import`.isNotEmpty()) }
                    busy = false
                    if (error != null) return@launch
                    onDismiss()
                    if (range == "picked") desk.ranging = true
                }
            }
        }
    }
}

/** 使用范围：两种里选一种，下面是那一种的名单，勾了就存。 */
@Composable
internal fun MemRangeSheet(desk: MemDesk, live: Boolean, onDismiss: () -> Unit) {
    val shelf = desk.shelf ?: return
    val home = remember(shelf) { memHome(shelf, "") }
    // 各台上的一起列
    var every by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(shelf, live) { if (live) call { desk.core.memoryList(desk.host, "*") }.fold({ every = it }, { desk.error = it.reason() }) }
    // 点了、主机还没回的：接着点的照它算
    var put by remember(every) { mutableStateOf<List<String>?>(null) }
    LaunchedEffect(desk.error) { if (desk.error != null) put = null }
    val all = every
    val chosen = put ?: remember(all) { all?.let { memChosen(it) }.orEmpty() }
    val offer = remember(all) { all?.let { desk.core.memoryChoices(desk.host, it) } }
    val pick = { all: Boolean -> if (all != home.all) desk.change { desk.core.memoryRange(desk.host, if (all) "all" else "picked") } }
    Sheet(onDismiss, stringResource(R.string.mcp_range), scroll = true, steady = true) {
        PickLine(stringResource(R.string.mcp_range_all), home.all, sub = stringResource(R.string.mem_all_note), enabled = live) { pick(true) }
        PickLine(stringResource(R.string.mcp_range_some), !home.all, enabled = live) { pick(false) }
        ErrorLine(desk.error)
        Lead(stringResource(if (home.all) R.string.mem_skip_note else R.string.mem_picked_note), Modifier.padding(top = 8.dp))
        if (offer == null) Waiting(stringResource(R.string.reading)) else key(home.all) {
            ItemPick(offer, chosen, hint = stringResource(R.string.mcp_range_filter), enabled = live) { next ->
                put = next
                desk.change { desk.core.memoryNames(desk.host, next) }
            }
        }
        Btns { Btn(stringResource(R.string.done), Modifier.weight(1f), Kind.MAIN, onClick = onDismiss) }
    }
}

/** 与其他项目共用：几台主机上的，按主机筛，选好才存。 */
@Composable
internal fun MemShareSheet(desk: MemDesk, key: String, live: Boolean, onDismiss: () -> Unit) {
    val scope = rememberCoroutineScope()
    var peers by remember { mutableStateOf<String?>(null) }
    var on by remember { mutableStateOf<List<String>>(emptyList()) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(key, live) {
        if (live && peers == null) call { desk.core.memoryPeers(desk.host, key) }.fold({
            peers = it
            on = memPeers(it).on
            error = null
        }, { error = it.reason() })
    }
    val got = peers
    val view = remember(got) { got?.let { memPeers(it) } }
    Sheet({ if (!busy) onDismiss() }, view?.title ?: stringResource(R.string.mem_share).removeSuffix("…"), scroll = true, steady = true) {
        when {
            got == null || view == null -> if (error == null) Waiting(stringResource(R.string.reading))
            view.items.isEmpty() -> Lead(stringResource(R.string.mem_no_peers))
            else -> {
                ItemPick(PickOffer(view.groups, view.items), on, hint = stringResource(R.string.mcp_range_filter), by = stringResource(R.string.host), enabled = !busy) { on = it }
                Lead(memSharing(got, on), Modifier.padding(top = 10.dp))
            }
        }
        ErrorLine(error)
        Btns {
            Btn(stringResource(R.string.cancel), Modifier.weight(1f), enabled = !busy, onClick = onDismiss)
            Btn(stringResource(R.string.save), Modifier.weight(1f), Kind.MAIN, enabled = live && view != null && on.toSet() != view.on.toSet(), busy = busy) {
                busy = true
                scope.launch {
                    error = desk.tried { desk.core.memoryShare(desk.host, got.orEmpty(), on) }
                    busy = false
                    if (error == null) onDismiss()
                }
            }
        }
    }
}

/** 整理：范围，用哪个模型。 */
@Composable
internal fun MemTidySheet(desk: MemDesk, place: String, live: Boolean, onDismiss: () -> Unit) {
    val scope = rememberCoroutineScope()
    val from = desk.from
    val view = remember(place) { memTidying(place, from?.title) }
    var at by remember { mutableStateOf(view.scopes.firstOrNull()?.code ?: "new") }
    var busy by remember { mutableStateOf(false) }
    var writer by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    // 从会话里点开的还没读过清单（设置在里面）
    LaunchedEffect(desk, live) {
        if (!live) return@LaunchedEffect
        if (desk.shelf == null) desk.load()
        if (desk.setting.isEmpty()) desk.loadPrograms()
    }
    val shelf = desk.shelf
    val setup = remember(shelf, desk.setting) { shelf?.let { memSetup(it, desk.setting) } }
    if (writer) return MemWriterSheet(desk, live) { writer = false }
    Sheet({ if (!busy) onDismiss() }, view.title, scroll = true) {
        if (view.scopes.isEmpty()) Lead(view.lead) else MemWays(view.scopes, at, !busy) { at = it }
        MenuSep()
        ValueRow(stringResource(R.string.mem_model), setup?.model.orEmpty(), onClick = if (setup == null || !live || busy) null else ({ writer = true }))
        if (!setup?.slow.isNullOrEmpty()) Lead(setup.slow)
        ErrorLine(error)
        Btns {
            Btn(stringResource(R.string.cancel), Modifier.weight(1f), enabled = !busy, onClick = onDismiss)
            Btn(stringResource(R.string.mem_start), Modifier.weight(1f), Kind.MAIN, enabled = live, busy = busy) {
                busy = true
                scope.launch {
                    var begun: MemShown? = null
                    error = desk.tried { desk.core.memoryTidy(desk.host, place, at, from?.id.orEmpty()).also { begun = memStarted(place, it) } }
                    busy = false
                    if (error != null) return@launch
                    // 接着看进度
                    desk.result = begun
                    onDismiss()
                }
            }
        }
    }
}

/** 整理用哪个预设、哪个模型：沿用一次性问答的，或者另选。选好存在主机上。 */
@Composable
internal fun MemWriterSheet(desk: MemDesk, live: Boolean, onDismiss: () -> Unit) {
    val shelf = desk.shelf ?: return
    val setup = remember(shelf, desk.setting) { memSetup(shelf, desk.setting) }
    val rule = remember { aiOneshotRule() }
    // 点了、主机还没回的：接着点的照它算
    var put by remember(setup.now) { mutableStateOf<AiNow?>(null) }
    LaunchedEffect(desk.error) { if (desk.error != null) put = null }
    val past = remember { AiPast() }
    DisposableEffect(past) { onDispose { past.destroy() } }
    var round by remember { mutableIntStateOf(0) }
    val now = put ?: setup.now
    val seat = setup.seats.firstOrNull { it.id == now.seat }
    val models = rememberModels(seat?.let { it.program to it.command }, live, round) { refresh, wait ->
        desk.core.memoryModels(desk.host, seat?.program.orEmpty(), seat?.command.orEmpty(), refresh, wait)
    }
    fun set(next: AiNow) {
        put = next
        val program = setup.seats.firstOrNull { it.id == next.seat }?.program ?: return
        desk.set(memSet(program = program, now = next))
    }
    PickSheet(stringResource(R.string.mem_model), onDismiss, scroll = false, steady = true) {
        PickLine(setup.follow, setup.follows, lines = 2, enabled = live) {
            desk.set(memSet(program = ""))
            onDismiss()
        }
        AiPanel(
            setup.seats,
            settled(models, rule, now),
            models,
            rule,
            enabled = live,
            onSeat = { set(past.turn(now, it)) },
            onPick = { set(settled(models, rule, it)) },
            onReload = { round++ },
        )
        ErrorLine(desk.error)
    }
}

// ---------------- 整理的进度、结果 ----------------

/** 正在整理的写做到哪了，做完了同一页换成结果：逐条看前后、撤销、采用。 */
@Composable
internal fun MemResultPage(desk: MemDesk, shown: MemShown, live: Boolean, onBack: () -> Unit) {
    val scope = rememberCoroutineScope()
    val key = shown.key
    var raw by remember(shown) { mutableStateOf<String?>(null) }
    var made by remember(shown) { mutableStateOf<MemTidied?>(null) }
    // 看着它做的那一次什么时候开始的
    var since by remember(shown) { mutableStateOf(shown.since) }
    // 点了取消：什么都没存下的就回去
    var stopping by remember(shown) { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val open = remember { mutableStateMapOf<String, Boolean>() }
    fun ask(block: () -> MemTidied) {
        if (busy) return
        busy = true
        error = null
        scope.launch {
            call(block).fold({ made = it }, { error = it.reason() })
            busy = false
        }
    }
    // 看过了：回去的那一页不再写「整理完成」
    val leave = {
        desk.reload()
        onBack()
    }
    BackHandler(onBack = leave)
    val turn = syncTurn(desk.host)
    LaunchedEffect(shown, live, turn) {
        if (!live || made != null) return@LaunchedEffect
        call {
            val book = desk.core.memoryBook(desk.host, key, "", "", "") ?: return@call null
            val run = memProgress(book, zoneMinutes())
            val trouble = if (since > 0uL) memBook(book, zoneMinutes()).project.trouble else ""
            Triple(book, run?.since, if (run == null) desk.core.memoryTidied(desk.host, key, since, trouble) else null)
        }.fold({ got ->
            error = null
            if (got == null) return@fold leave()
            raw = got.first
            since = got.second ?: since
            made = got.third
            if (stopping && got.third?.steps?.isEmpty() == true) leave()
        }, { error = it.reason() })
    }
    val run = rememberRun(if (made == null) raw else null)
    val view = made
    val stop = {
        stopping = true
        scope.launch {
            desk.tried { desk.core.memoryCancel(desk.host) }?.let {
                error = it
                stopping = false
            }
        }
        Unit
    }
    Page(
        head = { TopBar(run?.title ?: view?.title ?: stringResource(R.string.mem_result), leave) },
        foot = when {
            run != null -> ({ Btn(stringResource(R.string.mem_run_stop), kind = Kind.SOFT, wide = true, enabled = live, busy = stopping, onClick = stop) })
            view != null && (view.undo || view.again.isNotEmpty()) -> ({
                FootColumn {
                    if (view.again.isNotEmpty()) Btn(view.again, kind = Kind.MAIN, wide = true, enabled = live) { raw?.let { desk.tidying = memPlaceOf(it) } }
                    if (view.undo) Btn(stringResource(R.string.mem_undo_all), wide = true, enabled = live, busy = busy) { ask { desk.core.memoryUndo(desk.host, key, emptyList(), false) } }
                }
            })
            else -> null
        },
    ) { pad ->
        Rolling(pad) {
            ErrorLine(error)
            if (run != null) {
                Lead(run.about)
                run.parts.forEachIndexed { at, part -> MemPartRow(part, "part:$at", open) }
                Spacer(Modifier.height(18.dp))
                return@Rolling
            }
            if (view == null) {
                if (error == null && live) Waiting(stringResource(R.string.reading))
                return@Rolling
            }
            listOf(view.trouble, view.line).forEach { if (it.isNotEmpty()) Lead(it, color = kuai.fg) }
            if (view.left.isNotEmpty()) Lead(view.left)
            view.steps.forEach { step ->
                RowItem(
                    step.about,
                    lines = 3,
                    sub = listOf(step.tag, step.why).filter { it.isNotEmpty() }.joinToString(" · "),
                    subLines = 3,
                ) {
                    if (step.state.isNotEmpty()) Tail(step.state)
                    if (step.undo) TextLink(stringResource(R.string.mem_undo), enabled = live && !busy) { ask { desk.core.memoryUndo(desk.host, key, listOf(step.at), false) } }
                    if (step.accept) TextLink(stringResource(R.string.mem_accept), enabled = live && !busy) { ask { desk.core.memoryUndo(desk.host, key, listOf(step.at), true) } }
                }
                Column(Modifier.padding(horizontal = EDGE)) { FileDiff(step.view, header = true, "step:${step.at}", open) }
            }
            Spacer(Modifier.height(18.dp))
        }
    }
}

/** 整理的一批：看哪几个会话，做到哪了；点开是会话和写出的改动。没点过的只开着正在做的。 */
@Composable
private fun MemPartRow(part: MemPart, key: String, open: SnapshotStateMap<String, Boolean>) {
    val p = kuai
    val expanded = open[key] ?: (part.state == "run")
    val mark = @Composable {
        when (part.state) {
            "done" -> Ico(R.drawable.ic_circle_check, p.ga, 20.dp)
            "run" -> Sticks(20.dp)
            else -> Box(Modifier.size(7.dp).background(p.dim, CircleShape))
        }
    }
    RowItem(part.name, sub = part.said, lines = 2, off = part.state == "wait", lead = mark, onClick = { open[key] = !expanded }) {
        Ico(if (expanded) R.drawable.ic_chevron_down else R.drawable.ic_chevron_right, p.dim, 16.dp)
    }
    if (!expanded) return
    Column(Modifier.padding(start = EDGE + 36.dp, end = EDGE, bottom = 12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        part.talks.forEach { talk ->
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(7.dp)) {
                Ico(R.drawable.ic_message_square, p.mute, 14.dp)
                Text(talk.title, color = p.mute, fontSize = 14.sp, lineHeight = 20.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
                Text(talk.note, color = p.dim, fontSize = 13.sp, lineHeight = 20.sp, maxLines = 1)
            }
        }
        part.ops.forEach { op ->
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(op.tag, color = p.mute, fontSize = 14.5.sp, lineHeight = 21.sp, maxLines = 1)
                Text(op.about, color = p.fg, fontSize = 14.5.sp, lineHeight = 21.sp)
            }
        }
        if (part.none.isNotEmpty()) Text(part.none, color = p.mute, fontSize = 14.sp, lineHeight = 20.sp)
    }
}

// ---------------- 新建、编辑 ----------------

private fun draftOf(note: MemNote?) =
    if (note == null) MemDraft("", "", "", "project", "") else MemDraft(note.name, note.rev, note.about, note.code, note.text)

/** 新建、编辑一条。主机上的已经变了：不盖，写着的留着，由人选重新载入还是覆盖。[onDone] 是存成的那一条的名字。 */
@Composable
internal fun MemWritePage(desk: MemDesk, writing: MemWriting, live: Boolean, onDone: (String) -> Unit, onBack: () -> Unit) {
    val scope = rememberCoroutineScope()
    val key = writing.key
    var first by remember { mutableStateOf(draftOf(writing.note)) }
    var draft by remember { mutableStateOf(first) }
    var busy by remember { mutableStateOf(false) }
    var clash by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    var leaving by remember { mutableStateOf(false) }
    var picking by remember { mutableStateOf(false) }
    val dirty = draft != first
    val leave = { if (dirty) leaving = true else onBack() }
    BackHandler { if (!busy) leave() }
    fun put(next: MemDraft) {
        draft = next
        error = null
    }
    fun save(rev: String) {
        if (busy) return
        busy = true
        error = null
        scope.launch {
            call { desk.core.memorySave(desk.host, key, draft.copy(rev = rev)) }.fold({
                clash = it.clash
                if (it.clash.isEmpty()) {
                    desk.reload()
                    onDone(it.name)
                    onBack()
                }
            }, { error = it.reason() })
            busy = false
        }
    }
    /** 主机上现在的那一条 */
    fun latest(then: (MemNote) -> Unit) {
        scope.launch { call { desk.core.memoryRead(desk.host, key, first.name, "", zoneMinutes()) }.fold(then) { error = it.reason() } }
    }
    val kinds = remember { memKinds() }
    Page(
        head = { TopBar(stringResource(if (first.name.isEmpty()) R.string.mem_create else R.string.mem_edit), { if (!busy) leave() }, close = true) },
        foot = {
            FootColumn(error = error) {
                Btn(stringResource(R.string.save), kind = Kind.MAIN, wide = true, enabled = live && dirty && memReady(draft), busy = busy) { save(draft.rev) }
            }
        },
    ) { pad ->
        FormBody(pad) {
            if (clash.isNotEmpty()) {
                Column(Modifier.outdent()) {
                    Notice(R.drawable.ic_triangle_alert, clash)
                    Btns {
                        Btn(stringResource(R.string.note_reload), Modifier.weight(1f), enabled = live && !busy) {
                            latest {
                                first = draftOf(it)
                                draft = first
                                clash = ""
                            }
                        }
                        Btn(stringResource(R.string.overwrite), Modifier.weight(1f), enabled = live, busy = busy) { latest { save(it.rev) } }
                    }
                }
            }
            FormField(stringResource(R.string.mem_about), draft.about, { put(draft.copy(about = it)) }, hint = stringResource(R.string.mem_about_hint), mono = false)
            Column(Modifier.outdent().padding(top = 8.dp)) {
                ValueRow(stringResource(R.string.mem_kind), kinds.firstOrNull { it.code == draft.code }?.label.orEmpty()) { picking = true }
            }
            Column(Modifier.padding(top = 8.dp)) {
                FieldName(stringResource(R.string.mem_text))
                TextArea(draft.text) { put(draft.copy(text = it)) }
            }
        }
    }
    if (picking) {
        PickSheet(stringResource(R.string.mem_kind), { picking = false }) {
            kinds.forEach { one ->
                PickLine(one.label, one.code == draft.code) {
                    picking = false
                    put(draft.copy(code = one.code))
                }
            }
        }
    }
    if (leaving) {
        Confirm(stringResource(R.string.discard_title), "", stringResource(R.string.discard), onDismiss = { leaving = false }) {
            leaving = false
            onBack()
        }
    }
}

/** 写正文的：起码十行，写多了自己长高；回车是换行。 */
@Composable
private fun TextArea(value: String, onChange: (String) -> Unit) {
    val p = kuai
    val touch = remember { MutableInteractionSource() }
    val focused by touch.collectIsFocusedAsState()
    BasicTextField(
        value = value,
        onValueChange = onChange,
        minLines = 10,
        textStyle = TextStyle(color = p.fg, fontSize = 14.5.sp, lineHeight = 22.sp, fontFamily = FontFamily.Monospace),
        cursorBrush = SolidColor(p.fg),
        interactionSource = touch,
        modifier = Modifier.fillMaxWidth(),
        decorationBox = { inner -> Box(Modifier.fillMaxWidth().field(focused).padding(horizontal = 16.dp, vertical = 13.dp)) { inner() } },
    )
}
