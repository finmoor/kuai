package io.github.finmoor.kuai.ui

import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.offset
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.FieldFrom
import io.github.finmoor.kuai.core.FormItem
import io.github.finmoor.kuai.core.formCleared
import io.github.finmoor.kuai.core.secretRef
import io.github.finmoor.kuai.core.secretText
import io.github.finmoor.kuai.front.FormCell
import io.github.finmoor.kuai.front.ViewTab
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** 打开时各格里写着的（编号 → 文字，开关是 true、false）。 */
internal fun typedOf(cells: List<FormCell>): Map<String, String> = cells.associate { it.id to it.text }

/** 表单要问主机的：`from` 是选项由插件现给的格去问谁，没有的照普通的文字填；`refs`：密码能写成引用（向密钥来源取）。
 * `latin`：填的是地址、账号、路径这些，弹英文键盘（拼音键盘上的「.」打出来是「。」）。`saved`：改的是「远程」页的哪台，
 * 它存着的密码点「显示」时读出来，读出来的（格、原文）告诉 `seen`。 */
internal class FormSide(
    val core: Core,
    val host: String,
    val from: FieldFrom? = null,
    val refs: Boolean = false,
    val latin: Boolean = false,
    val saved: String = "",
    val seen: (String, String) -> Unit = { _, _ -> },
)

/** 插件在各台主机之间同步着：各台分别填写的格子，名称后面写「仅此主机」 */
private val LocalShared = compositionLocalOf { false }

/** 从密钥来源挑一条：给哪一格、哪个来源、现在选着的。 */
private class SecretAsk(val cell: FormCell, val source: ViewTab, val chosen: String)

/**
 * 插件要人填的几样画成表单（同电脑版 plugin_form.rs）：一栏一行，通知渠道、插件的设置、页面、途中问人的共用。
 * 有哪几格、写什么由核心算；[typed] 是各格里写着的，存的时候整份交给核心收。[errors] 是哪一格不对、为什么，写在
 * 那一格下面。
 */
@Composable
internal fun PluginForm(
    cells: List<FormCell>,
    typed: Map<String, String>,
    errors: Map<String, String> = emptyMap(),
    side: FormSide? = null,
    latin: Boolean = side?.latin == true,
    onChange: (Map<String, String>) -> Unit,
) {
    var picking by remember { mutableStateOf<FormCell?>(null) }
    var asking by remember { mutableStateOf<FormCell?>(null) }
    var secret by remember { mutableStateOf<SecretAsk?>(null) }
    // 选密钥来源：有好几个时
    var sourcing by remember { mutableStateOf<FormCell?>(null) }
    var open by remember { mutableStateOf(false) }
    // 从列表里选的：存的是它的值，名字写在框下面
    val names = remember { mutableStateMapOf<String, FormItem>() }
    val sources = remember(side) { side?.takeIf { it.refs }?.let { it.core.secretSources(it.host) }.orEmpty() }
    val shared = side != null && cells.any { it.local } && rememberHosts(side.core, side.host, live = true).shared
    val put = { cell: FormCell, next: String -> onChange(typed + (cell.id to next)) }
    val line: @Composable (FormCell) -> Unit = { cell ->
        val value = typed[cell.id].orEmpty()
        val error = errors[cell.id]
        when {
            cell.kind == "bool" -> Column(Modifier.padding(top = 14.dp)) {
                Box(Modifier.outdent()) { SwitchRow(cell.label, value == "true", sub = cell.hint.ifEmpty { null }, beside = if (cell.host.isNotEmpty()) ({ Beside(cell.host) }) else if (cell.local && shared) ({ Beside(stringResource(R.string.only_here)) }) else null) { put(cell, it.toString()) } }
                if (error != null) FieldError(error)
            }
            cell.kind == "secret" -> SecretField(cell, value, error, side, sources, { put(cell, it) }) {
                val from = if (value.isEmpty()) cell.from else secretRef(value)
                val known = sources.firstOrNull { it.key == from?.from } ?: sources.singleOrNull()
                if (known != null) secret = SecretAsk(cell, known, from?.takeIf { it.from == known.key }?.name.orEmpty()) else sourcing = cell
            }
            cell.source && side?.from != null -> {
                // 一开始就有值的问一次：值是编号的，下面写它的名字
                LaunchedEffect(cell.id) {
                    if (value.isNotEmpty() && cell.id !in names) {
                        call { side.core.fieldOptions(side.host, side.from, cell.id, cells, typed, "") }.onSuccess { found ->
                            found.firstOrNull { it.value == value }?.let { names[cell.id] = it }
                        }
                    }
                }
                val name = names[cell.id]?.takeIf { it.value == value && it.text != value }?.text
                Field(cell, value, listOfNotNull(name, cell.hint.ifEmpty { null }).joinToString("\n"), error, latin, { put(cell, it) }) {
                    FieldButton(R.drawable.ic_chevron_down, stringResource(R.string.pick)) { asking = cell }
                }
            }
            cell.kind == "choice" -> FieldBox(cell, error) {
                PickBox(cell.options.firstOrNull { it.value == value }?.label ?: cell.placeholder) { picking = cell }
            }
            cell.multiline -> FieldBox(cell, error) { Lines(value, cell.placeholder) { put(cell, it) } }
            else -> Field(cell, value, cell.hint, error, latin, { put(cell, it) })
        }
    }
    val more = cells.filter { it.advanced }
    // 收着的那几格有不对的：展开给他看
    val spread = open || more.any { it.id in errors }
    CompositionLocalProvider(LocalShared provides shared) {
        Column(Modifier.fillMaxWidth()) {
            cells.filter { !it.advanced }.forEach { line(it) }
            if (more.isNotEmpty()) {
                val p = kuai
                Row(
                    Modifier
                        .padding(top = 10.dp)
                        .tap(shape = RoundedCornerShape(12.dp)) { open = !spread }
                        .heightIn(min = 44.dp)
                        .padding(end = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Ico(if (spread) R.drawable.ic_chevron_down else R.drawable.ic_chevron_right, p.mute, size = 16.dp)
                    Text(stringResource(R.string.advanced_options), color = p.mute, fontSize = 14.5.sp, fontWeight = FontWeight.Medium)
                }
                if (spread) more.forEach { line(it) }
            }
        }
    }
    picking?.let { cell ->
        PickSheet(cell.label, onDismiss = { picking = null }) {
            cell.options.forEach { option ->
                PickLine(option.label, on = option.value == typed[cell.id].orEmpty()) {
                    picking = null
                    put(cell, option.value)
                }
            }
        }
    }
    asking?.let { cell ->
        val from = side?.from ?: return@let
        ItemSheet(
            cell.label,
            stringResource(R.string.search_options),
            stringResource(R.string.no_match_options),
            typed[cell.id].orEmpty(),
            load = { side.core.fieldOptions(side.host, from, cell.id, cells, typed, it) },
            onDismiss = { asking = null },
        ) {
            asking = null
            names[cell.id] = it
            put(cell, it.value)
        }
    }
    sourcing?.let { cell ->
        PickSheet(cell.label, onDismiss = { sourcing = null }) {
            sources.forEach { source ->
                PickLine(source.name, on = false, icon = { PluginIcon(source.icon, "secret", kuai.mute) }) {
                    sourcing = null
                    secret = SecretAsk(cell, source, "")
                }
            }
        }
    }
    secret?.let { ask ->
        if (side == null) return@let
        ItemSheet(
            stringResource(R.string.secret_title, ask.source.name),
            stringResource(R.string.secret_search),
            stringResource(R.string.secret_none),
            ask.chosen,
            note = stringResource(R.string.secret_note),
            // 没列出来的也能照名字填
            own = stringResource(R.string.secret_by_name),
            load = { side.core.secretItems(side.host, ask.source.key, it) },
            onDismiss = { secret = null },
        ) {
            secret = null
            put(ask.cell, secretText(ask.source.key, it.value))
        }
    }
}

/** 一栏：名字、框、哪里不对、说明；`aside` 是框下面右边的小按钮。 */
@Composable
private fun FieldBox(
    cell: FormCell,
    error: String?,
    note: String = cell.hint,
    aside: (@Composable () -> Unit)? = null,
    content: @Composable () -> Unit,
) {
    val p = kuai
    var writing by remember { mutableStateOf(false) }
    Column(Modifier.padding(top = 14.dp)) {
        // 各台各填一格的写哪台
        val at = cell.host.ifEmpty { if (cell.local && LocalShared.current) stringResource(R.string.only_here) else "" }
        FieldName(if (cell.required) cell.label + " *" else cell.label, at)
        Box(
            Modifier
                .fillMaxWidth()
                .onFocusChanged { writing = it.hasFocus }
                .field(writing && error == null)
                .then(if (error != null) Modifier.border(1.5.dp, p.bad, RoundedCornerShape(17.dp)) else Modifier),
        ) { content() }
        if (error != null) FieldError(error)
        if (note.isNotEmpty()) Text(note, color = p.mute, fontSize = 13.5.sp, lineHeight = 19.sp, modifier = Modifier.padding(top = 6.dp))
        // 小按钮的点按区比字大：往左挪，字和框对齐
        if (aside != null) FlowRow(Modifier.offset(x = (-10).dp)) { aside() }
    }
}

@Composable
private fun Beside(text: String) {
    Text(text, color = kuai.dim, fontSize = 13.sp, maxLines = 1, modifier = Modifier.padding(start = 8.dp))
}

@Composable
private fun FieldError(text: String) {
    Text(text, color = kuai.bad, fontSize = 13.5.sp, lineHeight = 19.sp, modifier = Modifier.padding(top = 6.dp))
}

/** 一格文字、数字；`trailing` 在框里的右边。 */
@Composable
private fun Field(
    cell: FormCell,
    value: String,
    note: String,
    error: String?,
    latin: Boolean,
    onChange: (String) -> Unit,
    trailing: (@Composable () -> Unit)? = null,
) {
    val keyboard = if (cell.kind == "number") KeyboardType.Number else if (latin) KeyboardType.Uri else KeyboardType.Text
    FieldBox(cell, error, note) { Input(value, cell.placeholder, keyboard, trailing, onChange = onChange) }
}

@Composable
private fun Input(
    value: String,
    hint: String,
    keyboard: KeyboardType,
    trailing: (@Composable () -> Unit)?,
    secret: Boolean = false,
    onChange: (String) -> Unit,
) {
    val p = kuai
    BasicTextField(
        value = value,
        onValueChange = onChange,
        singleLine = true,
        textStyle = TextStyle(color = p.fg, fontSize = 16.sp, fontFamily = if (secret) null else FontFamily.Monospace),
        cursorBrush = SolidColor(p.fg),
        visualTransformation = if (secret) PasswordVisualTransformation() else VisualTransformation.None,
        keyboardOptions = KeyboardOptions(keyboardType = keyboard, autoCorrectEnabled = false),
        modifier = Modifier.fillMaxWidth(),
        decorationBox = { inner ->
            Row(
                Modifier.fillMaxWidth().heightIn(min = 50.dp).padding(start = 16.dp, end = if (trailing != null) 4.dp else 16.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Box(Modifier.weight(1f), contentAlignment = Alignment.CenterStart) {
                    if (value.isEmpty() && hint.isNotEmpty()) {
                        Text(hint, color = p.mute, fontSize = 16.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                    inner()
                }
                trailing?.invoke()
            }
        },
    )
}

/** 能写几行的：起码四行，写多了自己长高；回车是换行。 */
@Composable
private fun Lines(value: String, hint: String, onChange: (String) -> Unit) {
    val p = kuai
    BasicTextField(
        value = value,
        onValueChange = onChange,
        minLines = 4,
        textStyle = TextStyle(color = p.fg, fontSize = 16.sp, lineHeight = 24.sp),
        cursorBrush = SolidColor(p.fg),
        // 常是一行一个的网址
        keyboardOptions = KeyboardOptions(autoCorrectEnabled = false),
        modifier = Modifier.fillMaxWidth(),
        decorationBox = { inner ->
            Box(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 13.dp)) {
                if (value.isEmpty() && hint.isNotEmpty()) Text(hint, color = p.mute, fontSize = 16.sp, lineHeight = 24.sp)
                inner()
            }
        },
    )
}

@Composable
internal fun FieldButton(icon: Int, label: String, onClick: () -> Unit) {
    Box(
        Modifier.tap(label, onClick = onClick).size(44.dp),
        contentAlignment = Alignment.Center,
    ) { Ico(icon, kuai.mute, size = 18.dp) }
}

/** 一格密码：自己填，或者写成引用（只写取自哪个来源的哪一条）。存着的点「显示」才读出来，能清掉。 */
@Composable
private fun SecretField(
    cell: FormCell,
    value: String,
    error: String?,
    side: FormSide?,
    sources: List<ViewTab>,
    onChange: (String) -> Unit,
    onPick: () -> Unit,
) {
    val p = kuai
    val empty = remember { formCleared() }
    val scope = rememberCoroutineScope()
    var shown by remember { mutableStateOf(false) }
    // 读出来写进格子的：没再改的，和没填过一样
    var seen by remember { mutableStateOf("") }
    var reading by remember { mutableStateOf(false) }
    var unread by remember { mutableStateOf<String?>(null) }
    val now by rememberUpdatedState(value)
    LaunchedEffect(value) {
        // 存好了、清掉了：又是没显示的样子
        if (seen.isNotEmpty() && (value.isEmpty() || value == empty)) {
            seen = ""
            shown = false
        }
    }
    val see: () -> Unit = {
        unread = null
        if (shown || value.isNotEmpty() || !cell.stored || side == null || side.saved.isEmpty()) {
            shown = !shown
        } else if (!reading) {
            reading = true
            scope.launch {
                call { side.core.sshSecretShow(side.host, side.saved, cell.id) }.fold({
                    // 读着的时候填了的不盖
                    if (now.isEmpty()) {
                        seen = it
                        side.seen(cell.id, it)
                        onChange(it)
                    }
                    shown = true
                }) { unread = it.reason() }
                reading = false
            }
        }
    }
    // 清掉以后又填、又删空：还是清掉
    var dropped by remember { mutableStateOf(false) }
    val cleared = value == empty
    val ref = remember(value, cell.from) { if (value.isEmpty()) cell.from else secretRef(value) }
    val kept = value.isEmpty() || value == seen
    val clearable = ref != null || (cell.stored && !cell.required && kept)
    val pickable = ref == null && sources.isNotEmpty() && (kept || cleared)
    val aside: (@Composable () -> Unit)? = if (!clearable && !pickable) {
        null
    } else {
        {
            if (clearable) {
                TextLink(stringResource(R.string.clear)) {
                    dropped = cell.stored
                    onChange(if (cell.stored) empty else "")
                }
            }
            if (pickable) {
                val one = sources.singleOrNull()
                TextLink(if (one != null) stringResource(R.string.secret_from, one.name) else stringResource(R.string.secret_from_source), onClick = onPick)
            }
        }
    }
    FieldBox(cell, error ?: unread, aside = aside) {
        if (ref != null) {
            Row(
                Modifier.fillMaxWidth().clickable(enabled = sources.isNotEmpty(), onClick = onPick).heightIn(min = 50.dp).padding(horizontal = 16.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(9.dp),
            ) {
                Ico(R.drawable.ic_key_round, p.mute, size = 17.dp)
                val source = remember(ref) { side?.core?.secretSource(side.host, ref.from) ?: ref.from }
                Text(source, color = p.mute, fontSize = 15.sp, maxLines = 1)
                Text(ref.name, color = p.fg, fontSize = 16.sp, maxLines = 1, overflow = TextOverflow.MiddleEllipsis, modifier = Modifier.weight(1f))
            }
        } else {
            Input(
                if (cleared) "" else value,
                if (cleared || dropped) "" else cell.placeholder,
                KeyboardType.Password,
                secret = !shown,
                trailing = {
                    FieldButton(
                        if (shown) R.drawable.ic_eye_off else R.drawable.ic_eye,
                        stringResource(if (shown) R.string.hide_password else R.string.show_password),
                        see,
                    )
                },
            ) { onChange(it.ifEmpty { if (dropped) empty else "" }) }
        }
    }
}

/** 问主机要的一列里挑一个：上面能搜，打字时等停一下再问（有的来源问一次要一两秒）。`own`：没列出来的照打的字用，写这个。 */
@Composable
private fun ItemSheet(
    title: String,
    hint: String,
    none: String,
    chosen: String,
    note: String = "",
    own: String = "",
    load: (String) -> List<FormItem>,
    onDismiss: () -> Unit,
    onPick: (FormItem) -> Unit,
) {
    val p = kuai
    var query by remember { mutableStateOf("") }
    var round by remember { mutableIntStateOf(0) }
    val found by produceState<Result<List<FormItem>>?>(null, query, round) {
        if (value?.isFailure == true) value = null
        if (query.isNotEmpty()) delay(300)
        value = call { load(query.trim()) }
    }
    PickSheet(title, onDismiss, scroll = false) {
        SearchField(query, hint) { query = it }
        val items = found?.getOrNull()
        val error = found?.exceptionOrNull()
        val typed = query.trim()
        val mine = typed.takeIf { own.isNotEmpty() && it.isNotEmpty() && items != null && items.none { one -> one.value == it } }
        when {
            error != null -> Row(Modifier.padding(start = EDGE, end = 14.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(
                    stringResource(R.string.read_failed, error.reason()),
                    color = p.bad,
                    fontSize = 14.sp,
                    lineHeight = 20.sp,
                    modifier = Modifier.weight(1f).padding(vertical = 10.dp),
                )
                TextLink(stringResource(R.string.retry)) { round++ }
            }
            items == null -> Row(Modifier.padding(horizontal = EDGE, vertical = 14.dp), horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
                Sticks(20.dp)
                Text(stringResource(R.string.reading), color = p.mute, fontSize = 15.sp)
            }
            items.isEmpty() && mine == null -> Lead(none, Modifier.padding(top = 10.dp))
            else -> LazyColumn {
                items(items) { one -> PickLine(one.text, on = one.value == chosen, sub = one.detail) { onPick(one) } }
                if (mine != null) item { PickLine(mine, on = false, sub = own) { onPick(FormItem(mine, mine, "")) } }
                if (note.isNotEmpty()) {
                    item { Lead(note, Modifier.padding(top = 10.dp)) }
                }
            }
        }
    }
}

/** 选一样的框：右边一个箭头，点开选。 */
@Composable
private fun PickBox(value: String, onClick: () -> Unit) {
    val p = kuai
    Row(
        Modifier.fillMaxWidth().clickable(onClick = onClick).heightIn(min = 50.dp).padding(start = 16.dp, end = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(value, color = p.fg, fontSize = 16.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
        Ico(R.drawable.ic_chevron_down, p.dim, size = 16.dp)
    }
}
