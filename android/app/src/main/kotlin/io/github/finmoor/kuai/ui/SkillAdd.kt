package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.skillFound
import io.github.finmoor.kuai.core.skillMarket
import io.github.finmoor.kuai.core.skillOne
import io.github.finmoor.kuai.core.skillSources
import io.github.finmoor.kuai.core.skillTyped
import io.github.finmoor.kuai.core.skillUpdating
import io.github.finmoor.kuai.front.Mark
import io.github.finmoor.kuai.front.SkillAllow
import io.github.finmoor.kuai.front.SkillFinding
import io.github.finmoor.kuai.front.SkillFound
import io.github.finmoor.kuai.front.SkillText
import io.github.finmoor.kuai.front.SkillTouched
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

// 技能怎么来的：添加（搜、写仓库地址或目录），取回来以后选哪几个；看内容、看本地改了什么、更新、确认会话加的。清单在
// Skills.kt。

/** 添加页写着的、搜到的、取回来的。 */
@Stable
internal class SkillAdding {
    var typed by mutableStateOf("")
    /** 搜到的（核心认的 JSON）；还没回来的是空的 */
    var found by mutableStateOf<String?>(null)
    /** 没搜成的原因 */
    var missed by mutableStateOf<String?>(null)
    /** 正在取哪一个；改了框里的字就不要了 */
    var fetching by mutableStateOf<String?>(null)
    var job: Job? = null
    /** 没取到的原因 */
    var error by mutableStateOf<String?>(null)
    /** 取回来、还没装的一批（核心认的 JSON），从哪取的、选着的几个 */
    var fetched by mutableStateOf<String?>(null)
    var source by mutableStateOf("")
    var picked by mutableStateOf<List<String>>(emptyList())

    fun type(text: String) {
        typed = text
        found = null
        missed = null
        error = null
        fetching = null
        job?.cancel()
    }
}

/** 停手多久（毫秒）才去搜 */
private const val PAUSE = 400L

/** 添加：一个输入框，搜，或者写仓库地址、主机上的目录；取回来以后换成选哪几个的那一页。 */
@Composable
internal fun SkillAddPage(desk: SkillDesk, adding: SkillAdding, live: Boolean, onPeek: (SkillPeek) -> Unit, onDone: () -> Unit) {
    val fetched = adding.fetched
    if (fetched != null) return SkillPickPage(desk, adding, fetched, live, onPeek, onDone)
    BackHandler {
        adding.job?.cancel()
        onDone()
    }
    val scope = rememberCoroutineScope()
    val typed = remember(adding.typed) { skillTyped(adding.typed) }
    val query = typed.query
    // 换了词，还没回来的不要了
    LaunchedEffect(query, adding) {
        if (query.isEmpty() || adding.found != null || adding.missed != null) return@LaunchedEffect
        delay(PAUSE)
        search(desk, adding, query)
    }
    fun fetch(source: String, only: String = "") {
        if (adding.fetching != null || !live) return
        adding.fetching = "$source\n$only"
        adding.error = null
        adding.job = scope.launch {
            val got = call { desk.core.skillsFetch(desk.host, source, only) }
            adding.fetching = null
            got.fold({
                val list = skillFound(it, emptyList()).list
                // 只有一个的直接选中
                adding.picked = list.singleOrNull()?.takeIf { one -> one.bad.isEmpty() }?.let { one -> listOf(one.name) }.orEmpty()
                adding.source = source
                adding.fetched = it
            }, { adding.error = it.reason() })
        }
    }
    val busy = adding.fetching
    Page(
        head = { TopBar(stringResource(R.string.skill_add), onDone) },
        foot = if (typed.source.isEmpty()) null else ({
            Btn(stringResource(R.string.continue_label), kind = Kind.MAIN, wide = true, enabled = live, busy = busy != null) { fetch(typed.source) }
        }),
    ) { pad ->
        Rolling(pad) {
            SearchField(adding.typed, stringResource(R.string.skill_add_hint), type = KeyboardType.Text, onDone = { if (typed.source.isNotEmpty()) fetch(typed.source) }, onChange = adding::type)
            ErrorLine(adding.error)
            /** 一行：点了取来看 */
            @Composable
            fun line(title: String, sub: String, mark: Mark, source: String, only: String, has: Boolean) {
                val go = if (has || !live || busy != null) null else ({ fetch(source, only) })
                RowItem(title, sub = sub, subLines = 2, lead = { MarkTile(mark) }, onClick = go) {
                    when {
                        has -> Tail(stringResource(R.string.mcp_has))
                        busy == "$source\n$only" -> Sticks(20.dp)
                    }
                }
            }
            when {
                typed.source.isNotEmpty() -> {
                    SectionLabel(stringResource(R.string.mcp_from))
                    Mono(typed.source)
                }
                query.isNotEmpty() -> {
                    val (found, missed) = adding.found to adding.missed
                    val list = remember(desk.shelf, found) { found?.let { skillMarket(desk.shelf.orEmpty(), it) } }
                    SectionLabel("skills.sh")
                    when {
                        missed != null -> Notice(R.drawable.ic_triangle_alert, stringResource(R.string.read_failed, missed)) {
                            TextLink(stringResource(R.string.retry), enabled = live) {
                                adding.missed = null
                                scope.launch { search(desk, adding, query) }
                            }
                        }
                        list == null -> Notice(0, stringResource(R.string.mcp_market_wait), spin = true)
                        list.isEmpty() -> Lead(stringResource(R.string.skill_market_none))
                        else -> list.forEach { line(it.name, listOf(it.source, it.installs).filled(), it.mark, it.source, it.name, it.has) }
                    }
                }
                else -> {
                    SectionLabel(stringResource(R.string.skill_common))
                    remember { skillSources() }.forEach { line(it.by, it.source, it.mark, it.source, "", false) }
                }
            }
            Spacer(Modifier.height(18.dp))
        }
    }
}

private suspend fun search(desk: SkillDesk, adding: SkillAdding, query: String) =
    call { desk.core.skillsSearch(desk.host, query) }.let { got ->
        // 等的时候框里又换了字
        if (skillTyped(adding.typed).query == query) got.fold({ adding.found = it }, { adding.missed = it.reason() })
    }

// ---------------- 选哪几个 ----------------

/** 取回来、还没装的一批：看过内容、要留意的几处，再装。 */
@Composable
private fun SkillPickPage(desk: SkillDesk, adding: SkillAdding, fetched: String, live: Boolean, onPeek: (SkillPeek) -> Unit, onDone: () -> Unit) {
    val scope = rememberCoroutineScope()
    val picked = adding.picked
    val view = remember(fetched, picked) { skillFound(fetched, picked) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    fun back() {
        if (!busy) adding.fetched = null
    }
    BackHandler(onBack = ::back)
    val able = view.list.filter { it.bad.isEmpty() }.map { it.name }
    val many = view.list.size > 1
    fun install() {
        if (busy) return
        busy = true
        error = null
        scope.launch {
            call { desk.core.skillsAdd(desk.host, fetched, picked, view.anyway) }.fold({
                desk.put(it)
                onDone()
            }, { error = it.reason() })
            busy = false
        }
    }
    Page(
        head = {
            TopBar(stringResource(R.string.skill_add), ::back, sub = adding.source, trail = if (!many || able.size < 2) null else ({
                TextLink(stringResource(R.string.skill_all), enabled = !busy) { adding.picked = if (picked.size == able.size) emptyList() else able }
            }))
        },
        foot = {
            FootColumn(view.note, error) {
                Btn(view.action, kind = Kind.MAIN, wide = true, enabled = live && picked.isNotEmpty(), busy = busy, onClick = ::install)
            }
        },
    ) { pad ->
        Rolling(pad) {
            view.list.forEach { one ->
                val on = one.name in picked
                FoundLine(
                    one,
                    picked = if (many) on else null,
                    onPick = if (!many || one.bad.isNotEmpty() || busy) null else ({ adding.picked = if (on) picked - one.name else picked + one.name }),
                ) { file -> onPeek(SkillPeek(one.name, file, fetched)) }
            }
            Spacer(Modifier.height(18.dp))
        }
    }
}

/** 一个：名称、多大、说明，要留意的几处；「查看内容」。 */
@Composable
private fun FoundLine(one: SkillFound, picked: Boolean?, onPick: (() -> Unit)?, onOpen: (String) -> Unit) {
    val p = kuai
    Row(
        Modifier
            .fillMaxWidth()
            .then(if (onPick != null) Modifier.rowTap(onClick = onPick) else Modifier)
            .padding(horizontal = EDGE, vertical = 10.dp),
        horizontalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        if (picked != null) CheckMark(picked, can = one.bad.isEmpty(), Modifier.padding(top = 2.dp)) else MarkTile(one.mark)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Text(one.name, color = p.fg, fontWeight = FontWeight.Medium)
            Note(one.size)
            Note(one.about)
            Note(one.bad, p.wait)
            Note(one.warn, p.wait)
            Findings(one.findings, onOpen)
            TextLink(stringResource(R.string.skill_open)) { onOpen("") }
        }
    }
}

@Composable
private fun Note(text: String, color: Color = kuai.mute, mono: Boolean = false) {
    if (text.isNotEmpty()) Text(text, color = color, fontSize = 13.5.sp, lineHeight = 19.sp, fontFamily = if (mono) FontFamily.Monospace else null)
}

/** 要留意的几处：为什么、在哪（点了看那个文件）、那一行原文。 */
@Composable
private fun Findings(list: List<SkillFinding>, onOpen: ((String) -> Unit)? = null) {
    list.forEach { one ->
        Column(
            Modifier
                .fillMaxWidth()
                .then(if (onOpen != null) Modifier.rowTap { onOpen(one.file) } else Modifier)
                .padding(vertical = 5.dp),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            Note(one.risk, kuai.wait)
            Note(one.at, mono = true)
            Note(one.text, kuai.fg, mono = true)
        }
    }
}

// ---------------- 看内容 ----------------

/** 读一个文件：还没读到的、没读到的原因。 */
private class Reading {
    var text by mutableStateOf<SkillText?>(null)
    var error by mutableStateOf<String?>(null)
}

@Composable
private fun rememberReading(desk: SkillDesk, peek: SkillPeek, file: String, live: Boolean): Reading {
    val read = remember(peek, file) { Reading() }
    LaunchedEffect(read, live) {
        if (!live || read.text != null) return@LaunchedEffect
        call { desk.core.skillsRead(desk.host, peek.fetched, peek.name, file) }.fold({
            read.text = it
            read.error = null
        }, { read.error = it.reason() })
    }
    return read
}

/** 正文：排成 Markdown，别的照原样显示。 */
@Composable
private fun TextBody(read: Reading, live: Boolean) {
    val text = read.text
    ErrorLine(read.error)
    if (text == null) {
        if (read.error == null && live) Waiting(stringResource(R.string.reading))
        return
    }
    val room = Modifier.padding(horizontal = EDGE, vertical = 6.dp)
    if (text.markdown) {
        Markdown(text.text, size = 15.5.sp, modifier = room)
    } else {
        SelectionContainer(room) { Text(text.text, color = kuai.fg, fontSize = 13.sp, lineHeight = 20.sp, fontFamily = FontFamily.Monospace) }
    }
    if (text.more > 0u) Lead(stringResource(R.string.more_lines, text.more.toInt()))
}

/** 选看哪个文件。 */
@Composable
private fun FilesSheet(title: String, files: List<String>, now: String, onDismiss: () -> Unit, onPick: (String) -> Unit) {
    Sheet(onDismiss, title, scroll = true) {
        files.forEach { one ->
            RowItem(one, lines = 2, icon = R.drawable.ic_file_text, on = one == now, onClick = { onPick(one) })
        }
    }
}

/** 一个技能的内容，右上角换文件。 */
@Composable
internal fun SkillTextPage(desk: SkillDesk, peek: SkillPeek, live: Boolean, onBack: () -> Unit) {
    BackHandler(onBack = onBack)
    var file by remember(peek) { mutableStateOf(peek.file) }
    var files by remember(peek) { mutableStateOf<List<String>>(emptyList()) }
    var picking by remember { mutableStateOf(false) }
    val read = rememberReading(desk, peek, file, live)
    LaunchedEffect(read.text) { read.text?.let { files = it.files } }
    val now = file.ifEmpty { files.firstOrNull().orEmpty() }
    Page(head = {
        TopBar(peek.name, onBack, sub = now.ifEmpty { null }, trail = if (files.size < 2) null else ({
            BarButton(R.drawable.ic_files, stringResource(R.string.files_group)) { picking = true }
        }))
    }) { pad ->
        Rolling(pad) {
            TextBody(read, live)
            Spacer(Modifier.height(18.dp))
        }
    }
    if (picking) {
        FilesSheet(stringResource(R.string.files_group), files, now, { picking = false }) {
            picking = false
            file = it
        }
    }
}

/** 确认会话里加的：看过内容和要留意的几处，「删除」「允许」。看到的是打开时的那一版，之后又变了的主机不认。 */
@Composable
internal fun SkillAllowPage(desk: SkillDesk, view: SkillAllow, live: Boolean, onBack: () -> Unit) {
    BackHandler(onBack = onBack)
    val peek = remember(view) { SkillPeek(view.name) }
    var file by remember(view) { mutableStateOf("") }
    // 要留意的几处：换着看文件时一直留着
    var first by remember(view) { mutableStateOf<SkillText?>(null) }
    var picking by remember { mutableStateOf(false) }
    val read = rememberReading(desk, peek, file, live)
    LaunchedEffect(read.text) { if (first == null) first = read.text }
    val seen = first
    val now = file.ifEmpty { seen?.files?.firstOrNull().orEmpty() }
    Page(
        head = {
            TopBar(view.title, onBack, close = true, trail = if (seen == null || seen.files.size < 2) null else ({
                BarButton(R.drawable.ic_files, stringResource(R.string.files_group)) { picking = true }
            }))
        },
        foot = {
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Btn(stringResource(R.string.delete), Modifier.weight(1f), Kind.BAD, wide = true, enabled = live) {
                    onBack()
                    desk.change { desk.core.skillsRemove(desk.host, view.name) }
                }
                // 没看到内容以前不能允许
                Btn(stringResource(R.string.allow_access), Modifier.weight(1f), Kind.MAIN, wide = true, enabled = live && seen != null) {
                    onBack()
                    desk.change { desk.core.skillsPermit(desk.host, view) }
                }
            }
        },
    ) { pad ->
        Rolling(pad) {
            Lead(view.from)
            if (view.about.isNotEmpty()) Lead(view.about, color = kuai.fg)
            if (seen != null && seen.findings.isNotEmpty()) {
                SectionLabel(seen.warn)
                Column(Modifier.padding(horizontal = EDGE)) { Findings(seen.findings) { file = it } }
                Lead(seen.note)
            }
            SectionLabel(now.ifEmpty { stringResource(R.string.skill_contents) })
            TextBody(read, live)
            Spacer(Modifier.height(18.dp))
        }
    }
    if (picking && seen != null) {
        FilesSheet(stringResource(R.string.files_group), seen.files, now, { picking = false }) {
            picking = false
            file = it
        }
    }
}

// ---------------- 本地改过的、更新 ----------------

/** 本地改过的，按文件合起来。 */
private class Touched(list: List<SkillTouched>?) {
    var list by mutableStateOf(list)
    var error by mutableStateOf<String?>(null)
}

@Composable
private fun rememberTouched(desk: SkillDesk, name: String, changed: List<String>, live: Boolean): Touched {
    val got = remember(name) { Touched(if (changed.isEmpty()) emptyList() else null) }
    LaunchedEffect(got, live) {
        if (!live || got.list != null) return@LaunchedEffect
        call { desk.core.skillsChanges(desk.host, name, changed) }.fold({
            got.list = it
            got.error = null
        }, { got.error = it.reason() })
    }
    return got
}

/** 一个文件在各处改了什么：点了展开。 */
@Composable
private fun Edits(one: SkillTouched, open: MutableMap<String, Boolean>) {
    Column(Modifier.padding(horizontal = EDGE)) {
        one.edits.forEachIndexed { at, edit ->
            Note(edit.place)
            FileDiff(edit.view, header = true, "${one.file}:$at", open)
            Note(edit.note)
        }
    }
}

/** 本地改了什么。 */
@Composable
internal fun SkillChangesPage(desk: SkillDesk, name: String, live: Boolean, onBack: () -> Unit) {
    BackHandler(onBack = onBack)
    val changed = remember(name) { skillOne(desk.shelf.orEmpty(), name)?.changed.orEmpty() }
    val got = rememberTouched(desk, name, changed, live)
    val open = remember { mutableStateMapOf<String, Boolean>() }
    // 只有一个的直接展开
    LaunchedEffect(got.list) { got.list?.singleOrNull()?.let { one -> one.edits.indices.forEach { open["${one.file}:$it"] = true } } }
    Page(head = { TopBar(name, onBack, sub = stringResource(R.string.skill_changed)) }) { pad ->
        Rolling(pad) {
            ErrorLine(got.error)
            val list = got.list
            when {
                list == null -> if (got.error == null && live) Waiting(stringResource(R.string.reading))
                list.isEmpty() -> Lead(stringResource(R.string.skill_same))
                else -> list.forEach { Edits(it, open) }
            }
            Spacer(Modifier.height(18.dp))
        }
    }
}

/** 更新：改过的选哪些换成新版，要留意的几处列出来。 */
@Composable
internal fun SkillUpdatePage(desk: SkillDesk, fresh: SkillFresh, live: Boolean, onBack: () -> Unit) {
    val scope = rememberCoroutineScope()
    val got = rememberTouched(desk, fresh.name, fresh.changed, live)
    val open = remember { mutableStateMapOf<String, Boolean>() }
    var take by remember { mutableStateOf<List<String>>(emptyList()) }
    var findings by remember { mutableStateOf(fresh.findings) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    BackHandler { if (!busy) onBack() }
    val list = got.list
    val view = remember(findings, list) { skillUpdating(fresh.name, list?.isNotEmpty() ?: true, findings) }
    fun send() {
        if (busy) return
        busy = true
        error = null
        scope.launch {
            call { desk.core.skillsUpdate(desk.host, fresh.name, take, view.anyway) }.fold({
                desk.put(it.shelf)
                if (it.findings.isEmpty()) onBack() else findings = it.findings
            }, { error = it.reason() })
            busy = false
        }
    }
    Page(
        head = { TopBar(view.title, { if (!busy) onBack() }, close = true) },
        foot = {
            FootColumn(view.note, error) {
                Btn(view.action, kind = Kind.MAIN, wide = true, enabled = live && list != null, busy = busy, onClick = ::send)
            }
        },
    ) { pad ->
        Rolling(pad) {
            if (view.warn.isNotEmpty()) {
                Lead(view.warn, color = kuai.wait)
                Column(Modifier.padding(horizontal = EDGE)) { Findings(view.findings) }
            }
            if (view.lead.isNotEmpty()) Lead(view.lead)
            ErrorLine(got.error)
            if (list == null && got.error == null && live) Waiting(stringResource(R.string.reading))
            list.orEmpty().forEach { one ->
                Edits(one, open)
                val on = one.file in take
                SwitchRow(stringResource(R.string.skill_take), on, enabled = !busy) { take = if (on) take - one.file else take + one.file }
            }
            Spacer(Modifier.height(18.dp))
        }
    }
}
