package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.memKinds
import io.github.finmoor.kuai.core.memReady
import io.github.finmoor.kuai.core.memSetup
import io.github.finmoor.kuai.core.memTidying
import io.github.finmoor.kuai.core.memTurningOn
import io.github.finmoor.kuai.front.MemDraft
import io.github.finmoor.kuai.front.MemNote
import io.github.finmoor.kuai.front.MemTidied
import io.github.finmoor.kuai.front.MemWay
import io.github.finmoor.kuai.front.Tool
import io.github.finmoor.kuai.front.WriterModel
import kotlinx.coroutines.launch

// 记忆的几个弹层和页面（清单、一个项目在 Memory.kt）：开启、整理、选程序和模型，整理结果，新建和编辑。

/** 几种办法里选一个，带着各自的后果。 */
@Composable
private fun MemWays(list: List<MemWay>, now: String, enabled: Boolean, onPick: (String) -> Unit) = list.forEach { one ->
    PickLine(one.title, one.code == now, sub = one.note, subLines = 3, enabled = enabled) { onPick(one.code) }
}

/** 开启一个项目的：Claude Code 已有的选怎么处理。 */
@Composable
internal fun MemOnSheet(desk: MemDesk, place: String, live: Boolean, onDismiss: () -> Unit) {
    val scope = rememberCoroutineScope()
    val view = remember(place) { memTurningOn(place) }
    var how by remember { mutableStateOf(view.ways.firstOrNull()?.code ?: "none") }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    Sheet({ if (!busy) onDismiss() }, view.title, scroll = true) {
        SheetText(view.lead)
        MemWays(view.ways, how, !busy) { how = it }
        ErrorLine(error)
        Btns {
            Btn(stringResource(R.string.cancel), Modifier.weight(1f), enabled = !busy, onClick = onDismiss)
            Btn(stringResource(R.string.turn_on), Modifier.weight(1f), Kind.MAIN, enabled = live, busy = busy) {
                busy = true
                scope.launch {
                    error = desk.tried { desk.core.memorySwitch(desk.host, place, true, how) }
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
    val view = remember(place) { memTidying(place, from?.title, zoneMinutes()) }
    var at by remember { mutableStateOf(view.scopes.first().code) }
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
    if (writer) return Sheet({ writer = false }, stringResource(R.string.mem_model), scroll = true) { MemWriterRows(desk, live) { writer = false } }
    Sheet({ if (!busy) onDismiss() }, view.title, scroll = true) {
        MemWays(view.scopes, at, !busy) { at = it }
        MenuSep()
        ValueRow(stringResource(R.string.mem_model), setup?.model.orEmpty(), onClick = if (setup == null || !live || busy) null else ({ writer = true }))
        ErrorLine(error)
        Btns {
            Btn(stringResource(R.string.cancel), Modifier.weight(1f), enabled = !busy, onClick = onDismiss)
            Btn(stringResource(R.string.mem_start), Modifier.weight(1f), Kind.MAIN, enabled = live, busy = busy) {
                busy = true
                scope.launch {
                    error = desk.tried { desk.core.memoryTidy(desk.host, place, at, from?.id.orEmpty()) }
                    busy = false
                    if (error == null) onDismiss()
                }
            }
        }
    }
}

/** 整理用哪家程序、哪个模型：沿用一次性问答的，或者另选。选好存在主机上。 */
@Composable
internal fun MemWriterRows(desk: MemDesk, live: Boolean, onDone: () -> Unit) {
    val shelf = desk.shelf ?: return
    val setup = remember(shelf, desk.setting) { memSetup(shelf, desk.setting) }
    val used = setup.programs.firstOrNull { it.on }
    var models by remember(used?.id) { mutableStateOf<List<WriterModel>?>(null) }
    var error by remember(used?.id) { mutableStateOf<String?>(null) }
    var round by remember { mutableIntStateOf(0) }
    LaunchedEffect(used?.id, used?.command, round, live) {
        if (used == null || !live) return@LaunchedEffect
        error = null
        call { desk.core.memoryModels(desk.host, used.id, used.command, used.model, round > 0) }.fold({ models = it }, { error = it.reason() })
    }
    PickLine(setup.follow, setup.follows, lines = 2) {
        desk.set(memSet(program = ""))
        onDone()
    }
    setup.programs.forEach { one ->
        val lead = @Composable { ToolIco(Tool.Program(one.id), 20.dp, faint = !one.installed) }
        val sub = if (one.installed) "" else stringResource(R.string.not_installed)
        PickLine(one.name, one.on, sub = sub, icon = lead, enabled = live && one.installed) { if (!one.on) desk.set(memSet(program = one.id)) }
    }
    if (used == null) return
    SectionLabel(stringResource(R.string.model))
    val list = models
    when {
        error != null -> {
            ErrorLine(error)
            TextLink(stringResource(R.string.retry), enabled = live) { round++ }
        }
        list == null -> Waiting(stringResource(R.string.reading))
        else -> list.forEach { one ->
            PickLine(one.name, one.id == used.model, sub = one.detail, enabled = live) {
                desk.set(memSet(program = used.id, model = one.id))
                onDone()
            }
        }
    }
}

// ---------------- 整理结果 ----------------

/** 上次整理改了什么：逐条看前后、撤销、采用。 */
@Composable
internal fun MemResultPage(desk: MemDesk, key: String, live: Boolean, onBack: () -> Unit) {
    val scope = rememberCoroutineScope()
    var made by remember(key) { mutableStateOf<MemTidied?>(null) }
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
        scope.launch { desk.load() }
        onBack()
    }
    BackHandler(onBack = leave)
    LaunchedEffect(key, live) { if (live && made == null) ask { desk.core.memoryTidied(desk.host, key) } }
    val view = made
    Page(
        head = { TopBar(stringResource(R.string.mem_result), leave) },
        foot = if (view?.undo != true) null else ({
            Btn(stringResource(R.string.mem_undo_all), wide = true, enabled = live, busy = busy) { ask { desk.core.memoryUndo(desk.host, key, emptyList(), false) } }
        }),
    ) { pad ->
        Rolling(pad) {
            ErrorLine(error)
            if (view == null) {
                if (error == null && live) Waiting(stringResource(R.string.reading))
                return@Rolling
            }
            Lead(view.line, color = kuai.fg)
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
                    onDone(it.name)
                    onBack()
                }
            }, { error = it.reason() })
            busy = false
        }
    }
    /** 主机上现在的那一条 */
    fun latest(then: (MemNote) -> Unit) {
        scope.launch { call { desk.core.memoryRead(desk.host, key, first.name, zoneMinutes()) }.fold(then) { error = it.reason() } }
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
