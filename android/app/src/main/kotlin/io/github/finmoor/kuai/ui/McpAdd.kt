package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.McpAdopted
import io.github.finmoor.kuai.core.mcpAdd
import io.github.finmoor.kuai.core.mcpAdopting
import io.github.finmoor.kuai.core.mcpCheck
import io.github.finmoor.kuai.core.mcpDraftNew
import io.github.finmoor.kuai.core.sourceService
import io.github.finmoor.kuai.front.McpAllow
import io.github.finmoor.kuai.front.McpChosen
import io.github.finmoor.kuai.front.McpDraft
import io.github.finmoor.kuai.front.McpEntry
import io.github.finmoor.kuai.front.McpField
import io.github.finmoor.kuai.front.McpGroup
import io.github.finmoor.kuai.front.McpTook
import io.github.finmoor.kuai.front.McpVar
import io.github.finmoor.kuai.front.Tool
import kotlinx.coroutines.launch

// MCP 服务怎么来的：添加（搜常用的和各个来源、粘贴）、填写的表单、接管各程序自己配的、确认会话加的。清单在 Mcp.kt。

/** 粘贴的几条里不要的、没加成的；输入框里的字变了重来。 */
@Stable
internal class McpPicks {
    var skipped by mutableStateOf<Set<Int>>(emptySet())
    var failed by mutableStateOf<Map<Int, String>>(emptyMap())
}

/** 添加：一个输入框，搜常用的、各个来源里的，或者粘贴网址、命令、JSON。 */
@Composable
internal fun McpAddPage(
    desk: McpDesk,
    live: Boolean,
    typed: String,
    onTyped: (String) -> Unit,
    picks: McpPicks,
    shelf: SourceShelf,
    onForm: (McpDraft?) -> Unit,
    onSources: () -> Unit,
    onDone: () -> Unit,
    onBack: () -> Unit,
) {
    BackHandler(onBack = onBack)
    val scope = rememberCoroutineScope()
    val view = remember(desk.board, typed) { desk.board?.let { mcpAdd(it, typed) } }
    val context = LocalContext.current
    val scroll = rememberScrollState()
    // 正在加粘贴的
    var busy by remember { mutableStateOf(false) }
    val entries = view?.entries.orEmpty()
    val many = entries.size > 1
    val on = entries.indices.filter { !entries[it].has && it !in picks.skipped }
    /** 有要填的先开表单，不然直接加；回没成的原因。 */
    suspend fun add(index: Int): String? =
        call { desk.core.mcpSaveNew(desk.host, typed, index.toUInt(), "") }.fold({
            desk.saved(it)
            null
        }, { it.reason() })
    fun fill(index: Int) = onForm(mcpDraftNew(typed, index.toUInt(), ""))
    fun addPasted() {
        if (busy) return
        if (!many && entries[0].ask) return fill(0)
        busy = true
        scope.launch {
            var bad = false
            for (index in on) {
                val why = add(index)
                if (why != null) bad = true
                picks.failed = if (why == null) picks.failed - index else picks.failed + (index to why)
            }
            busy = false
            if (!bad) onDone()
        }
    }
    Page(
        head = {
            TopBar(stringResource(R.string.mcp_add_title), onBack, trail = if (!live || !desk.core.canSources(desk.host)) null else ({
                BarButton(R.drawable.ic_library, stringResource(R.string.sources), onClick = onSources)
            }))
        },
        foot = if (entries.isEmpty() || (!many && entries[0].has)) null else ({
            val text = when {
                many -> stringResource(R.string.mcp_add_count, on.size)
                entries[0].ask -> stringResource(R.string.mcp_add_ellipsis)
                else -> stringResource(R.string.add)
            }
            Btn(text, kind = Kind.MAIN, wide = true, enabled = live && on.isNotEmpty(), busy = busy, onClick = ::addPasted)
        }),
    ) { pad ->
        Rolling(pad, scroll) {
            SearchField(typed, stringResource(R.string.mcp_add_hint), type = KeyboardType.Text, onChange = onTyped)
            ErrorLine(view?.bad)
            if (view == null) {
                ErrorLine(desk.error)
                if (desk.error == null && live) Waiting(stringResource(R.string.reading))
                return@Rolling
            }
            if (entries.isNotEmpty()) SectionLabel(stringResource(R.string.mcp_will_add), note = if (many) entries.size.toString() else "")
            entries.forEachIndexed { index, entry ->
                EntryLine(
                    entry,
                    picked = if (many) index in on else null,
                    failed = picks.failed[index].orEmpty(),
                    onFill = if (many && entry.blank && !entry.has && live) ({ fill(index) }) else null,
                ) { picks.skipped = if (index in on) picks.skipped + index else picks.skipped - index }
            }
            if (entries.isEmpty() && view.bad.isEmpty()) {
                ShelfList(shelf, view.query, desk.board.orEmpty(), live, scroll) { row ->
                    val site = if (row.able || row.site.isEmpty()) null else ({ openUrl(context, row.site) })
                    ShelfRow(row, busy = false, enabled = live, onSite = site) { onForm(sourceService(shelf.answers(), shelf.query, row.url, row.index)) }
                }
            }
            Spacer(Modifier.height(18.dp))
        }
    }
}

/** 粘贴的一条：名称、传输方式、运行什么或连哪里、全部变量、没用上的字段。`picked`：好几条时勾没勾。 */
@Composable
private fun EntryLine(entry: McpEntry, picked: Boolean?, failed: String, onFill: (() -> Unit)?, onPick: () -> Unit) {
    val p = kuai
    Row(
        Modifier
            .fillMaxWidth()
            .then(if (picked != null && !entry.has) Modifier.rowTap(onClick = onPick) else Modifier)
            .padding(horizontal = EDGE, vertical = 10.dp),
        horizontalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        if (picked != null) CheckMark(picked, can = !entry.has, Modifier.padding(top = 2.dp)) else MarkTile(entry.mark)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(entry.name, color = p.fg, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
                McpChip(entry.transport)
            }
            Small(entry.at, mono = true)
            entry.vars.forEach { VarLine(it) }
            Small(entry.ignored)
            Small(entry.warn, p.wait)
            Small(failed, p.bad)
        }
        if (entry.has) Tail(stringResource(R.string.mcp_has))
        if (onFill != null) TextLink(stringResource(R.string.mcp_fill), onClick = onFill)
    }
}

@Composable
private fun Small(text: String, color: Color = kuai.mute, mono: Boolean = false) {
    if (text.isNotEmpty()) Text(text, color = color, fontSize = 13.5.sp, lineHeight = 19.sp, fontFamily = if (mono) FontFamily.Monospace else null)
}

/** 一个变量：名称、写着的值（密钥是圆点）。 */
@Composable
private fun VarLine(value: McpVar) = Small("${value.name}  ${value.shown}", if (value.missing) kuai.wait else kuai.mute, mono = true)

// ---------------- 填写 ----------------

/** 添加、编辑一个：名称、命令或网址、环境变量或请求头。 */
@Composable
internal fun McpForm(desk: McpDesk, first: McpDraft, live: Boolean, onBack: () -> Unit, onSaved: () -> Unit) {
    BackHandler(onBack = onBack)
    val p = kuai
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    var draft by remember { mutableStateOf(first) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    // 「登录客户端」多半用不着，收着
    var client by remember { mutableStateOf(first.client.isNotEmpty()) }
    val said = remember(desk.board, draft) { mcpCheck(desk.board.orEmpty(), draft) }
    fun put(next: McpDraft) {
        draft = next
        error = null
    }
    fun field(at: Int, next: McpField) = put(draft.copy(vars = draft.vars.mapIndexed { index, one -> if (index == at) next else one }))
    fun save() {
        if (busy) return
        busy = true
        error = null
        scope.launch {
            call { desk.core.mcpSave(desk.host, desk.board.orEmpty(), draft) }.fold({
                desk.saved(it, draft.id)
                onSaved()
            }) { error = it.reason() }
            busy = false
        }
    }
    Page(
        head = { TopBar(draft.title, onBack, close = true) },
        foot = {
            FootColumn(error = error) {
                Btn(stringResource(if (draft.id.isEmpty()) R.string.add else R.string.save), kind = Kind.MAIN, wide = true, enabled = live, busy = busy, onClick = ::save)
            }
        },
    ) { pad ->
        FormBody(pad) {
            FormField(stringResource(R.string.name), draft.name, { put(draft.copy(name = it)) }, mono = false)
            FormField(
                stringResource(if (draft.cmd) R.string.mcp_command else R.string.mcp_url),
                draft.at,
                { put(draft.copy(at = it)) },
                hint = stringResource(if (draft.cmd) R.string.mcp_command_hint else R.string.mcp_url_hint),
                note = if (draft.cmd) stringResource(R.string.mcp_command_note) else null,
            )
            Column(Modifier.outdent()) { SectionLabel(stringResource(if (draft.cmd) R.string.mcp_env else R.string.mcp_headers)) }
            draft.vars.forEachIndexed { at, one ->
                FormField(
                    stringResource(R.string.name),
                    one.name,
                    { field(at, one.copy(name = it)) },
                    hint = stringResource(if (draft.cmd) R.string.mcp_env_hint else R.string.mcp_header_hint),
                )
                FormField(
                    stringResource(R.string.mcp_value),
                    one.value,
                    { field(at, one.copy(value = it)) },
                    hint = if (said.kept.getOrNull(at) == true) stringResource(R.string.mcp_kept) else "",
                    secret = one.secret,
                    note = one.hint.ifEmpty { null },
                    before = one.prefix,
                )
                Column(Modifier.outdent()) {
                    SwitchRow(stringResource(R.string.mcp_secret), one.secret) { field(at, one.copy(secret = it)) }
                    RowItem(stringResource(R.string.remove), icon = R.drawable.ic_x, onClick = { put(draft.copy(vars = draft.vars.filterIndexed { index, _ -> index != at })) })
                    if (at < draft.vars.lastIndex) MenuSep()
                }
            }
            Column(Modifier.outdent()) {
                if (draft.link.isNotEmpty()) RowItem(stringResource(R.string.mcp_get_key), icon = R.drawable.ic_external_link, onClick = { openUrl(context, draft.link) })
                RowItem(stringResource(R.string.add), icon = R.drawable.ic_plus, onClick = { put(draft.copy(vars = draft.vars + McpField("", "", "", true, ""))) })
                said.notes.forEach { note -> Lead(note.text, color = if (note.warn) p.wait else p.mute) }
                if (!draft.cmd) {
                    SectionLabel(stringResource(R.string.mcp_client))
                    if (!client) RowItem(stringResource(R.string.mcp_fill), icon = R.drawable.ic_pen, onClick = { client = true })
                }
            }
            if (!draft.cmd && client) {
                FormField(stringResource(R.string.mcp_client_id), draft.client, { put(draft.copy(client = it)) })
                FormField(
                    stringResource(R.string.mcp_client_secret),
                    draft.clientSecret,
                    { put(draft.copy(clientSecret = it)) },
                    hint = if (said.clientKept) stringResource(R.string.mcp_kept) else "",
                    secret = true,
                    note = said.clientNote,
                )
            }
        }
    }
}

// ---------------- 接管 ----------------

/** 由 Kuai 接管各程序自己配的：逐个选内容、留在原处还是移过来。[only] 是只接管这一行，空着是全部。有没做成的才列结果。 */
@Composable
internal fun McpAdoptPage(desk: McpDesk, only: String, live: Boolean, onBack: () -> Unit) {
    BackHandler(onBack = onBack)
    val p = kuai
    val scope = rememberCoroutineScope()
    var chosen by remember { mutableStateOf<List<McpChosen>>(emptyList()) }
    var done by remember { mutableStateOf<List<McpTook>?>(null) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    fun send(then: (List<McpTook>) -> Unit, block: () -> McpAdopted) {
        if (busy) return
        busy = true
        error = null
        scope.launch {
            call(block).fold({
                then(it.done)
                desk.saved(it.board)
            }) { error = it.reason() }
            busy = false
        }
    }
    val results = done
    if (results != null) {
        Page(
            head = { TopBar(stringResource(R.string.mcp_adopt_result), onBack, close = true) },
            foot = { FootColumn(error = error) { Btn(stringResource(R.string.done), kind = Kind.MAIN, wide = true, enabled = !busy, onClick = onBack) } },
        ) { pad ->
            Rolling(pad) {
                results.forEachIndexed { index, one ->
                    RowItem(
                        one.name,
                        sub = listOf(one.text, one.backup).filled("\n"),
                        subLines = 6,
                        subColor = if (one.bad) p.bad else null,
                        lead = { Ico(if (one.bad) R.drawable.ic_circle_x else R.drawable.ic_check, if (one.bad) p.bad else p.ico, 20.dp) },
                        beside = { McpChip(one.program) },
                    ) {
                        if (one.bad) TextLink(stringResource(R.string.retry), enabled = live && !busy) {
                            send({ got -> got.firstOrNull()?.let { done = results.toMutableList().apply { set(index, it) } } }) {
                                desk.core.mcpAdoptRetry(desk.host, one.pick)
                            }
                        }
                    }
                }
            }
        }
        return
    }
    val board = desk.board.orEmpty()
    val view = remember(board, chosen, only) { mcpAdopting(board, only, chosen) }
    fun set(group: McpGroup, on: Boolean = group.on, pick: UInt = group.pick, stay: Boolean = group.stay) {
        chosen = chosen.filter { it.key != group.key } + McpChosen(group.key, on, pick, stay)
    }
    Page(
        head = { TopBar(view.title, onBack, close = true) },
        foot = {
            FootColumn(error = error) {
                Btn(view.action, kind = Kind.MAIN, wide = true, enabled = live && view.count > 0u, busy = busy) {
                    send({ list -> if (list.any { it.bad }) done = list else onBack() }) { desk.core.mcpAdopt(desk.host, board, only, chosen) }
                }
            }
        },
    ) { pad ->
        Rolling(pad) {
            view.groups.forEach { group ->
                val sole = group.choices.singleOrNull()
                if (only.isEmpty()) {
                    RowItem(
                        group.name,
                        sub = listOf(group.note, sole?.at.orEmpty(), sole?.vars.orEmpty()).filled("\n"),
                        subLines = 5,
                        lead = { CheckMark(group.on) },
                        onClick = { set(group, on = !group.on) },
                    )
                } else if (sole != null) {
                    Mono(listOf(sole.at, sole.vars).filled("\n"))
                } else {
                    Lead(group.note)
                }
                if (sole == null) {
                    // 内容不同的几种：选一种
                    group.choices.forEachIndexed { at, choice ->
                        PickLine(
                            choice.by,
                            on = group.on && at.toUInt() == group.pick,
                            sub = listOf(choice.at, choice.vars).filled("\n"),
                            subLines = 4,
                            icon = { ToolIco(Tool.Program(choice.program), 20.dp) },
                            enabled = group.on,
                        ) { set(group, pick = at.toUInt()) }
                    }
                }
                if (!group.on) return@forEach
                if (only.isEmpty()) {
                    Segments(group.ways.map { it.title }, group.ways.indexOfFirst { it.stay == group.stay }, Modifier.padding(start = EDGE, end = EDGE, bottom = 8.dp), small = true) {
                        set(group, stay = group.ways[it].stay)
                    }
                } else {
                    MenuSep()
                    group.ways.forEach { way -> PickLine(way.title, on = way.stay == group.stay, sub = way.note, subLines = 4) { set(group, stay = way.stay) } }
                }
                if (group.why.isNotEmpty()) Lead(group.why)
            }
            val lines = view.drops + view.keeps
            if (lines.isNotEmpty()) Lead(lines.joinToString("\n"), Modifier.padding(top = 10.dp))
            Spacer(Modifier.height(10.dp))
        }
    }
}

// ---------------- 确认会话加的 ----------------

/** 确认会话里加的、改的一个：写出全部内容，「移除」「允许」。看到的是打开时的那一版，之后又变了的主机不认。 */
@Composable
internal fun McpAllowSheet(desk: McpDesk, view: McpAllow, live: Boolean, onFill: () -> Unit, onDismiss: () -> Unit) {
    Sheet(onDismiss, view.title, scroll = true) {
        SheetText(view.from)
        FieldNote(view.lead)
        Mono(view.at)
        Column(Modifier.padding(horizontal = EDGE, vertical = 4.dp)) { view.vars.forEach { VarLine(it) } }
        if (view.range.isNotEmpty()) Field(stringResource(R.string.mcp_range), view.range)
        if (view.off.isNotEmpty()) Field(stringResource(R.string.mcp_unused), view.off)
        Btns {
            when {
                view.renew.isNotEmpty() -> Btn(stringResource(R.string.cancel), Modifier.weight(1f), onClick = onDismiss)
                else -> Btn(stringResource(R.string.remove), Modifier.weight(1f), enabled = live) {
                    onDismiss()
                    desk.change { desk.core.mcpRemove(desk.host, view.id) }
                }
            }
            Btn(view.action, Modifier.weight(1f), Kind.MAIN, enabled = live) {
                onDismiss()
                val fill = view.renew.isNotEmpty() && view.vars.isNotEmpty()
                desk.change({ if (fill) onFill() else desk.check(listOf(view.id)) }) { desk.core.mcpPermit(desk.host, view) }
            }
        }
    }
}

@Composable
private fun FieldNote(text: String) = Text(text, color = kuai.mute, fontSize = 13.5.sp, lineHeight = 19.sp, modifier = Modifier.padding(start = EDGE, end = EDGE, top = 4.dp, bottom = 2.dp))
