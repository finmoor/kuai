package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.NoteText
import io.github.finmoor.kuai.core.fileAt
import io.github.finmoor.kuai.core.memBook
import io.github.finmoor.kuai.core.memMain
import io.github.finmoor.kuai.core.memoryBlocks
import io.github.finmoor.kuai.front.MemoryPage
import io.github.finmoor.kuai.front.MemoryRow
import io.github.finmoor.kuai.front.RuleRow
import kotlinx.coroutines.launch

// 「详情」里点开的指令、记忆：盖住对话的一整页，读写照文件。

/** 目录 [dir] 里的一份 [name]：读到的，正在写的。 */
@Stable
private class Note(val dir: String, val name: String) {
    var read by mutableStateOf<NoteText?>(null)
    var typed by mutableStateOf(TextFieldValue())
    var error by mutableStateOf<String?>(null)
    var saving by mutableStateOf(false)

    /** 读了以后别处改过：没存 */
    var clash by mutableStateOf(false)

    val dirty: Boolean get() = read?.let { it.text != typed.text } == true

    suspend fun load(core: Core, host: String) {
        clash = false
        call { core.readNote(host, dir, name) }.fold(
            {
                read = it
                typed = TextFieldValue(it.text)
                error = null
            },
            { error = it.reason() },
        )
    }

    /** 存下了是 true。`force`：别处改过也换掉。 */
    suspend fun save(core: Core, host: String, force: Boolean = false): Boolean {
        val was = read ?: return false
        val text = typed.text
        saving = true
        error = null
        val done = call { core.writeNote(host, dir, name, text, was.stamp, force) }.fold(
            { stamp ->
                clash = stamp == null
                if (stamp != null) read = NoteText(text, true, "", stamp)
                stamp != null
            },
            {
                error = it.reason()
                false
            },
        )
        saving = false
        return done
    }

    /** 不要改的。 */
    fun drop() {
        typed = TextFieldValue(read?.text.orEmpty())
        clash = false
        error = null
    }
}

/** 没存的先问一句再做 `then`。 */
@Composable
private fun Discard(note: Note, onDismiss: () -> Unit, then: () -> Unit) {
    Confirm(stringResource(R.string.discard_title), "", stringResource(R.string.discard), onDismiss = onDismiss) {
        note.drop()
        then()
    }
}

/** 编辑框和上面的提示：出错的、别处改过的。占满剩下的地方，长了自己滚。 */
@Composable
private fun ColumnScope.NoteEditor(core: Core, host: String, note: Note, onSaved: () -> Unit) {
    val p = kuai
    val scope = rememberCoroutineScope()
    val read = note.read
    if (note.clash) {
        Notice(R.drawable.ic_triangle_alert, stringResource(R.string.note_clash))
        Btns(Modifier.padding(bottom = 10.dp)) {
            Btn(stringResource(R.string.note_reload), Modifier.weight(1f)) { scope.launch { note.load(core, host) } }
            Btn(stringResource(R.string.overwrite), Modifier.weight(1f), busy = note.saving) { scope.launch { if (note.save(core, host, force = true)) onSaved() } }
        }
    }
    if (read == null) {
        if (note.error == null) return Waiting(stringResource(R.string.reading))
        return Empty(R.drawable.ic_triangle_alert, note.error!!, action = stringResource(R.string.retry)) {
            note.error = null
            scope.launch { note.load(core, host) }
        }
    }
    ErrorLine(note.error)
    if (read.readonly.isNotEmpty()) Notice(R.drawable.ic_info, read.readonly, p.mute)
    val touch = remember { MutableInteractionSource() }
    val focused by touch.collectIsFocusedAsState()
    val style = TextStyle(color = p.fg, fontSize = 14.sp, lineHeight = 22.sp, fontFamily = FontFamily.Monospace)
    BasicTextField(
        value = note.typed,
        onValueChange = { note.typed = it },
        readOnly = read.readonly.isNotEmpty() || note.saving,
        textStyle = style,
        cursorBrush = SolidColor(p.fg),
        interactionSource = touch,
        modifier = Modifier.weight(1f).fillMaxWidth().padding(horizontal = 20.dp).field(focused),
        decorationBox = { inner ->
            Box(Modifier.fillMaxSize().padding(horizontal = 16.dp, vertical = if (headerHidden()) 6.dp else 14.dp)) {
                if (note.typed.text.isEmpty() && !read.exists) Text(stringResource(R.string.note_missing), style = style.copy(color = p.mute))
                inner()
            }
        },
    )
}

/** 底下的「取消」「保存」。 */
@Composable
private fun NoteButtons(note: Note, live: Boolean, onCancel: () -> Unit, onSave: () -> Unit) = Btns(Modifier.outdent(20.dp)) {
    Btn(stringResource(R.string.cancel), Modifier.weight(1f), Kind.SOFT, onClick = onCancel)
    Btn(stringResource(R.string.save), Modifier.weight(1f), Kind.MAIN, enabled = live && note.dirty, busy = note.saving, onClick = onSave)
}

/** 编辑框四周让开多少。横屏打字（`tight`）只剩一条缝：底栏不画，一直到输入法上面。 */
@Composable
private fun editRoom(pad: PaddingValues, tight: Boolean): PaddingValues =
    if (tight) PaddingValues(top = pad.calculateTopPadding(), bottom = WindowInsets.ime.asPaddingValues().calculateBottomPadding() + 8.dp) else pad

/** 「打开文件」：叠一页查看它。 */
@Composable
private fun OpenButton(note: Note) {
    val nav = LocalFileNav.current ?: return
    if (note.read?.exists == true) {
        BarButton(R.drawable.ic_eye, stringResource(R.string.open_file)) { nav.push(FilePage.View(fileAt(note.dir, note.name))) }
    }
}

@Composable
private fun PathText(core: Core, host: String, dir: String, name: String) {
    Text(
        remember(dir, name) { core.notePath(host, dir, name) },
        color = kuai.mute,
        fontSize = 13.sp,
        lineHeight = 19.sp,
        fontFamily = FontFamily.Monospace,
        maxLines = 1,
        overflow = TextOverflow.MiddleEllipsis,
        modifier = Modifier.padding(start = EDGE, end = EDGE, bottom = 10.dp),
    )
}

/** 指令：此项目、仅自己、所有项目各一份，改了保存。 */
@Composable
internal fun RulesScreen(core: Core, host: String, rules: List<RuleRow>, live: Boolean, onBack: () -> Unit) {
    // 有的先看头一份
    var at by remember { mutableIntStateOf(rules.indexOfFirst { it.exists }.coerceAtLeast(0)) }
    val rule = rules.getOrNull(at) ?: return
    val notes = remember { HashMap<String, Note>() }
    val note = notes.getOrPut(rule.scope) { Note(rule.dir, rule.name) }
    val scope = rememberCoroutineScope()
    LaunchedEffect(note, live) { if (live && note.read == null) note.load(core, host) }
    // 没存就切标签、离开的：先问
    var asking by remember { mutableStateOf<(() -> Unit)?>(null) }
    val leave = { then: () -> Unit -> if (note.dirty) asking = then else then() }
    BackHandler { leave(onBack) }
    val tight = headerHidden()
    Page(
        head = { TopBar(stringResource(R.string.rules), { leave(onBack) }) { OpenButton(note) } },
        foot = if (tight) null else ({ NoteButtons(note, live, onCancel = { leave(onBack) }) { scope.launch { if (note.save(core, host)) onBack() } } }),
    ) { pad ->
        Below(editRoom(pad, tight)) {
            Column(Modifier.weight(1f).wide()) {
                if (!tight) {
                    Levels(rules.map { it.scope to it.label }, rule.scope) { scope -> leave { at = rules.indexOfFirst { it.scope == scope } } }
                    // 横屏矮：说明让给编辑框
                    if (isLandscape()) {
                        Spacer(Modifier.height(8.dp))
                    } else {
                        Text(rule.note, color = kuai.mute, fontSize = 14.5.sp, lineHeight = 22.sp, modifier = Modifier.padding(start = EDGE, end = EDGE, top = 8.dp, bottom = 2.dp))
                    }
                    PathText(core, host, rule.dir, rule.name)
                }
                NoteEditor(core, host, note, onBack)
            }
        }
    }
    asking?.let { then ->
        Discard(note, { asking = null }) {
            asking = null
            then()
        }
    }
}

/** 程序自己的记忆：先列出来，点进去看、改、删。[mind]：所在项目的（[Details.mind]），没开 Kuai 的记忆的能开启。 */
@Composable
internal fun MemoriesScreen(core: Core, host: String, id: String, mind: String?, live: Boolean, onBack: () -> Unit) {
    val scope = rememberCoroutineScope()
    val desk = remember(core, host) { MemDesk(core, host, scope) }
    val able = remember(mind) { mind != null && !memBook(mind, 0).project.on }
    val said = LocalDesk.current
    val used = stringResource(R.string.mem_used)
    // 开了：这一份不再用
    LaunchedEffect(desk.turn) { if (desk.turn > 0) onBack() }
    var page by remember { mutableStateOf<MemoryPage?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var turn by remember { mutableIntStateOf(0) }
    var open by remember { mutableStateOf<String?>(null) }
    val list = rememberLazyListState()
    LaunchedEffect(live, turn) {
        if (live) call { core.chatMemories(host, id) }.fold({ page = it; error = null }, { error = it.reason() })
    }
    val now = page
    val row = now?.rows?.firstOrNull { it.file == open }
    if (now != null && row != null) {
        MemoryScreen(core, host, id, now.dir, row, live, onChanged = { turn++ }) { open = null }
        return
    }
    BackHandler(onBack = onBack)
    Page(head = { TopBar(stringResource(R.string.memories), onBack, sub = now?.rows?.count { !it.index }?.toString()) }) { pad ->
        when {
            now == null && error != null -> Below(pad) { Empty(R.drawable.ic_triangle_alert, error!!, action = stringResource(R.string.retry)) { turn++ } }
            now == null -> Below(pad) { Waiting(stringResource(R.string.reading)) }
            else -> BoxWithConstraints(Modifier.fillMaxSize()) {
                LazyColumn(Modifier.fillMaxSize(), list, pad.wideIn(maxWidth)) {
                    if (able && mind != null) item {
                        Notice(R.drawable.ic_info, stringResource(R.string.mem_own_note), kuai.mute) {
                            TextLink(stringResource(if (memMain(mind)) R.string.use else R.string.mem_turn_on), enabled = live) { desk.putToUse(mind) { said?.say(used) } }
                        }
                    }
                    if (now.rows.isEmpty()) item { Blank(R.drawable.ic_brain, stringResource(R.string.no_memories)) }
                    items(now.rows, key = { it.file }) { one ->
                        RowItem(one.name, sub = one.about, subLines = 2, onClick = { open = one.file }) { Tail(one.kind) }
                    }
                }
            }
        }
    }
    MemSheets(desk, live)
}

/** 一条记忆：正文，「编辑」「删除」（索引不能删）。 */
@Composable
private fun MemoryScreen(core: Core, host: String, id: String, dir: String, row: MemoryRow, live: Boolean, onChanged: () -> Unit, onBack: () -> Unit) {
    val scope = rememberCoroutineScope()
    val note = remember(row.file) { Note(dir, row.file) }
    LaunchedEffect(note, live) { if (live && note.read == null) note.load(core, host) }
    var editing by remember(row.file) { mutableStateOf(false) }
    var deleting by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var asking by remember { mutableStateOf(false) }
    // 改完了：回去看
    val stop = { if (note.dirty) asking = true else editing = false }
    val saved = {
        editing = false
        onChanged()
    }
    BackHandler { if (editing) stop() else onBack() }
    val tight = editing && headerHidden()
    Page(
        head = {
            TopBar(row.name, { if (editing) stop() else onBack() }, sub = listOf(row.kind, whenText(row.updated)).filter { it.isNotEmpty() }.joinToString(" · ")) {
                if (!editing) OpenButton(note)
            }
        },
        foot = if (tight) null else ({
            if (editing) {
                NoteButtons(note, live, onCancel = stop) { scope.launch { if (note.save(core, host)) saved() } }
            } else {
                Btns(Modifier.outdent(20.dp)) {
                    if (!row.index) Btn(stringResource(R.string.delete), Modifier.weight(1f), Kind.SOFT, enabled = live, busy = busy) { deleting = true }
                    Btn(stringResource(R.string.notify_edit), Modifier.weight(1f), Kind.MAIN, enabled = live && note.read?.readonly?.isEmpty() == true) { editing = true }
                }
            }
        }),
    ) { pad ->
        val read = note.read
        if (editing || read == null) {
            Below(editRoom(pad, tight)) { Column(Modifier.weight(1f).wide()) { NoteEditor(core, host, note, saved) } }
        } else {
            Rolling(pad) {
                ErrorLine(note.error)
                if (row.about.isNotEmpty()) Lead(row.about)
                PathText(core, host, dir, row.file)
                Markdown(remember(read.text) { memoryBlocks(read.text) }, modifier = Modifier.padding(horizontal = EDGE))
            }
        }
    }
    if (asking) {
        Discard(note, { asking = false }) {
            asking = false
            editing = false
        }
    }
    if (deleting) {
        Confirm(stringResource(R.string.delete_memory_title), stringResource(R.string.delete_memory_body, row.name), stringResource(R.string.delete), onDismiss = { deleting = false }) {
            deleting = false
            busy = true
            scope.launch {
                call { core.deleteMemory(host, id, row.file) }.fold(
                    {
                        onChanged()
                        onBack()
                    },
                    { note.error = it.reason() },
                )
                busy = false
            }
        }
    }
}
