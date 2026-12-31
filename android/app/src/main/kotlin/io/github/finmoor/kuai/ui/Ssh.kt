package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.HostView
import io.github.finmoor.kuai.core.PromptKind
import io.github.finmoor.kuai.core.PromptView
import io.github.finmoor.kuai.core.SshHostRow
import io.github.finmoor.kuai.core.SshPage
import io.github.finmoor.kuai.core.SshTermRow
import io.github.finmoor.kuai.front.TermState
import kotlinx.coroutines.launch

// 首页的「远程」：主机表保存在当前主机上，由它发起连接。这里是列表、终端、快捷命令；详情、来源、网页视图见 Remote.kt，
// 添加、编辑见 RemoteForm.kt。

/** 首页的几个标签。 */
enum class HomeTab { SESSIONS, TASKS, REMOTE, PLUGINS }

/** 搜索框里像是要直接连的：`用户@地址`、带点的地址，或者 IPv6。 */
internal fun looksLikeAddress(text: String): Boolean {
    val t = halfWidth(text)
    return t.isNotEmpty() && !t.contains(' ') && (t.contains('@') || t.contains('.') || t.contains(':'))
}

/** 首页的「远程」一页：已打开的终端和网页视图、按分组的主机（自动列出的在最后）。`query` 是底部搜索框里写的；[onEdit] 是
 * 编辑哪一台。 */
@Composable
internal fun SshHome(
    core: Core,
    host: HostView,
    page: SshPage?,
    query: String,
    state: LazyListState,
    pad: PaddingValues,
    onOpen: (String, String) -> Unit,
    onAdd: (String) -> Unit,
    onEdit: (String) -> Unit,
) {
    val scope = rememberCoroutineScope()
    var opening by remember { mutableStateOf<String?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var info by remember { mutableStateOf<String?>(null) }
    fun open(id: String) {
        if (opening != null) return
        opening = id
        error = null
        scope.launch {
            call { core.remoteOpen(host.id, id, "") }.fold({ onOpen(it.host, it.term) }, { error = it.reason() })
            opening = null
        }
    }
    when {
        page == null -> Below(pad) { Waiting(stringResource(R.string.reading)) }
        page.groups.isEmpty() && page.open.isEmpty() && query.isBlank() -> Below(pad) {
            Empty(R.drawable.ic_server, stringResource(R.string.no_hosts), body = stringResource(R.string.remote_saved_on, host.name))
        }
        else -> SshList(core, host.id, page, query.trim(), state, pad, opening, error, onOpen, ::open, { info = it }) { onAdd(query.trim()) }
    }
    val id = info
    if (id != null) {
        val connected = page?.groups.orEmpty().any { group -> group.hosts.any { it.id == id && it.connected } }
        RemoteHostSheet(
            core,
            host.id,
            id,
            connected,
            page?.groupOptions.orEmpty(),
            onDismiss = { info = null },
            onEdit = {
                info = null
                onEdit(id)
            },
        ) {
            info = null
            open(id)
        }
    }
}

@Composable
private fun SshList(
    core: Core,
    host: String,
    page: SshPage,
    query: String,
    state: LazyListState,
    pad: PaddingValues,
    opening: String?,
    error: String?,
    onView: (String, String) -> Unit,
    onOpen: (String) -> Unit,
    onInfo: (String) -> Unit,
    onQuick: () -> Unit,
) {
    val p = kuai
    val q = query.lowercase()
    // 拼音键盘打出来的「。」「：」也认
    val typed = halfWidth(query)
    fun SshHostRow.hit() = q.isEmpty() || listOf(name, address, look.way, look.system, lack).any { it.lowercase().contains(q) || it.contains(typed, ignoreCase = true) }
    val terms = page.open.filter { q.isEmpty() || it.name.lowercase().contains(q) || it.label.lowercase().contains(q) }
    // 没列到主机的来源也在：上面写着为什么、能立即更新
    val groups = page.groups.map { g -> g.copy(hosts = g.hosts.filter { it.hit() }) }.filter { it.hosts.isNotEmpty() || (q.isEmpty() && it.source != null) }
    // 输入的就是某台主机的地址：不再提示「连接 …」
    val known = page.groups.any { g -> g.hosts.any { it.address.equals(typed, true) || it.name.equals(query, true) } }
    // 原来停在最上面的，多出「已打开」时仍在最上面
    LaunchedEffect(terms.isEmpty()) {
        if (terms.isEmpty()) return@LaunchedEffect
        withFrameNanos {}
        if (state.firstVisibleItemIndex == 1 && state.firstVisibleItemScrollOffset == 0) state.scrollToItem(0)
    }
    // 横屏时内容限宽居中，滑动仍是整个宽度
    BoxWithConstraints(Modifier.fillMaxSize()) {
        LazyColumn(Modifier.fillMaxSize(), state, pad.wideIn(maxWidth)) {
            if (!error.isNullOrEmpty()) item { ErrorLine(error) }
            if (looksLikeAddress(query) && !known) {
                item { RowItem(stringResource(R.string.connect_to, typed), icon = R.drawable.ic_plus, onClick = onQuick) }
            }
            if (terms.isNotEmpty()) {
                item(key = "open") {
                    Column {
                        SectionLabel(stringResource(R.string.open_terms), terms.size.toString(), first = true)
                        terms.forEach { row -> TermLine(row) { onView(row.host, row.id) } }
                    }
                }
            }
            itemsIndexed(groups, key = { _, it -> "g:" + it.id }) { i, group ->
                Column {
                    val source = group.source
                    val first = i == 0 && terms.isEmpty()
                    when {
                        source != null -> SourceHead(core, host, source, first)
                        // 只有未分组的主机时没有名称
                        group.name.isNotEmpty() -> SectionLabel(group.name, group.hosts.size.toString(), first = first)
                    }
                    group.hosts.forEach { row ->
                        // 缺插件的、手机上打不开的：点了看为什么
                        HostLine(row, busy = opening == row.id, onInfo = { onInfo(row.id) }) {
                            if (row.way.views.isEmpty()) onInfo(row.id) else onOpen(row.id)
                        }
                    }
                }
            }
            if (q.isNotEmpty() && terms.isEmpty() && groups.isEmpty() && !looksLikeAddress(query)) {
                item { Blank(R.drawable.ic_search, stringResource(R.string.no_match_hosts)) }
            }
        }
    }
}

@Composable
private fun stateWord(state: TermState): Pair<String, Color> {
    val p = kuai
    return when (state) {
        TermState.CONNECTED -> stringResource(R.string.host_connected) to p.mute
        TermState.CONNECTING -> stringResource(R.string.host_connecting) to p.mute
        TermState.FAILED -> stringResource(R.string.connection_failed) to p.bad
        TermState.LOST -> stringResource(R.string.connection_lost) to p.mute
        TermState.UNKNOWN -> stringResource(R.string.status_unknown) to p.mute
    }
}

/** 一个打开着的终端、网页视图：名称和第几个，右边写没连上的状态，下面是屏幕上最后一行。 */
@Composable
private fun TermLine(row: SshTermRow, onClick: () -> Unit) {
    val p = kuai
    RowItem(
        row.name,
        sub = if (row.state == TermState.FAILED && row.reason.isNotEmpty()) row.reason else row.preview,
        lead = {
            if (row.view == "web") WayIcon(row.way.id, row.way.icon, p.mute, 20.dp) else Ico(R.drawable.ic_terminal, p.mute, size = 20.dp)
        },
        beside = { Text(row.label, color = p.dim, fontSize = 14.sp, maxLines = 1, modifier = Modifier.padding(start = 8.dp)) },
        onClick = onClick,
    ) {
        // 连着的不写
        val (word, color) = stateWord(row.state)
        if (row.state == TermState.CONNECTING) Sticks(20.dp) else if (row.state != TermState.CONNECTED) Tail(word, color)
    }
}

/** 一台主机：前面系统标志，名称、经哪台连，下面是连接方式的小牌和地址；右边写已连接。没开着的、手机上打不开的、缺插件的淡一档。按住也是看信息。 */
@Composable
private fun HostLine(row: SshHostRow, busy: Boolean, onInfo: () -> Unit, onClick: () -> Unit) {
    // 容器这类的地址就是名字：不写两遍
    val more = listOfNotNull(row.lack.ifEmpty { null }, if (row.off) stringResource(R.string.offline) else null)
    val address = row.address.takeIf { it.isNotEmpty() && (it != row.name || more.isEmpty()) }
    val off = row.off || row.way.views.isEmpty()
    RowItem(
        row.name,
        sub = (listOfNotNull(address) + more).joinToString(" · "),
        off = off,
        lead = { HostMark(row.look, row.way, 36.dp, off = off) },
        subLead = if (row.lack.isEmpty()) ({ WayTag(row.look, row.way) }) else null,
        beside = if (row.route.isEmpty()) null else ({ Route(row.route, row.pinned) }),
        onLong = onInfo,
        onClick = onClick,
    ) {
        if (busy) Sticks(20.dp) else if (row.connected) Tail(stringResource(R.string.host_connected))
        RoundButton(R.drawable.ic_info, stringResource(R.string.host_info), Modifier.offset(x = 9.dp), Round.BARE, 36.dp, 18.dp, onClick = onInfo)
    }
}

/** 连接方式的图标：SSH 是自己的，插件的用它带的，没带的画通用的。 */
@Composable
internal fun WayIcon(way: String, svg: String, tint: Color, size: Dp) {
    if (way.isEmpty()) Ico(R.drawable.ic_server, tint, size) else PluginIcon(svg, "connect", tint, size)
}

/** 名称后面：经哪台连（路径图标），固定的标图钉。 */
@Composable
private fun Route(text: String, pinned: Boolean) {
    val p = kuai
    Row(
        Modifier.padding(start = 9.dp).widthIn(max = 120.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Ico(if (pinned) R.drawable.ic_pin else R.drawable.ic_route, p.dim, size = 13.dp)
        Text(text, color = p.dim, fontSize = 14.sp, lineHeight = 20.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

/** 表单里的一个输入框：上面是名称，下面可以有说明。`before`：框里固定写在前面的一段，不用填。 */
@Composable
internal fun FormField(
    label: String,
    value: String,
    onChange: (String) -> Unit,
    modifier: Modifier = Modifier,
    hint: String = "",
    mono: Boolean = true,
    number: Boolean = false,
    secret: Boolean = false,
    note: String? = null,
    before: String = "",
) {
    val p = kuai
    Column(modifier.padding(top = 14.dp)) {
        FieldName(label)
        val source = remember { MutableInteractionSource() }
        val focused by source.collectIsFocusedAsState()
        BasicTextField(
            value = value,
            onValueChange = onChange,
            singleLine = true,
            textStyle = TextStyle(color = p.fg, fontSize = 16.sp, fontFamily = if (mono && !secret) FontFamily.Monospace else null),
            interactionSource = source,
            cursorBrush = SolidColor(p.fg),
            visualTransformation = if (secret) PasswordVisualTransformation() else VisualTransformation.None,
            keyboardOptions = KeyboardOptions(
                keyboardType = when {
                    secret -> KeyboardType.Password
                    number -> KeyboardType.Number
                    mono -> KeyboardType.Uri
                    else -> KeyboardType.Text
                },
                autoCorrectEnabled = false,
            ),
            modifier = Modifier.fillMaxWidth(),
            decorationBox = { inner ->
                Row(Modifier.fillMaxWidth().field(focused).heightIn(min = 50.dp).padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
                    if (before.isNotEmpty()) Text(before, color = p.mute, fontSize = 16.sp, maxLines = 1)
                    Box(Modifier.weight(1f), contentAlignment = Alignment.CenterStart) {
                        if (value.isEmpty() && hint.isNotEmpty()) {
                            Text(hint, color = p.mute, fontSize = 16.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                        inner()
                    }
                }
            },
        )
        if (note != null) Text(note, color = p.mute, fontSize = 13.5.sp, lineHeight = 19.sp, modifier = Modifier.padding(top = 6.dp))
    }
}

/** 远程主机的终端：和会话页的终端同一套画面、按键栏、输入框；右上角是快捷命令和「更多」（结束终端…）。没连上、
 * 断了时「重新连接」另开一个终端。`of` 是哪台的；`onOpen` 换成看它的另一个终端，空的是网页视图。 */
@Composable
fun SshTermScreen(
    core: Core,
    host: HostView,
    id: String,
    of: String,
    page: SshPage?,
    onOpen: (String) -> Unit,
    onBack: () -> Unit,
) {
    BackHandler(onBack = onBack)
    val p = kuai
    val scope = rememberCoroutineScope()
    val control = remember(id) { TermControl() }
    var snippets by remember { mutableStateOf(false) }
    var menu by remember { mutableStateOf(false) }
    var ending by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    // 刚打开时列表里可能还没有它：先用上次的。结束后 kuaid 把它从列表里拿掉（`gone`），是怎么断的由
    // 终端自己的提示条说
    var last by remember(id) { mutableStateOf<SshTermRow?>(null) }
    val listed = page?.open?.firstOrNull { it.id == id }
    listed?.let { last = it }
    val row = last
    val gone = listed == null && row != null
    // 一开就没连上的，终端没在列表里出现过：名字从主机那张表里找
    val saved = page?.groups?.firstNotNullOfOrNull { group -> group.hosts.firstOrNull { it.id == of } }
    val name = row?.name ?: saved?.name.orEmpty()
    var reconnecting by remember(id) { mutableStateOf(false) }
    fun reconnect() {
        if (reconnecting) return
        reconnecting = true
        error = null
        scope.launch {
            call { core.remoteOpen(host.id, of, "terminal") }.fold({ onOpen(it.term) }, {
                error = it.reason()
                reconnecting = false
            })
        }
    }
    Column(Modifier.fillMaxSize().background(p.bg).statusBarsPadding()) {
        // 「经由」后面是这次经过的几台：发起的电脑、经的那台、跳板机
        val via = row?.path?.takeIf { it.isNotEmpty() }?.let { "${host.name} › $it" } ?: host.name
        TopBar(name, onBack, sub = row?.let { stringResource(R.string.ssh_term_sub, it.label, via) }) {
            BarButton(R.drawable.ic_zap, stringResource(R.string.snippets)) { snippets = true }
            BarButton(R.drawable.ic_ellipsis, stringResource(R.string.more)) { menu = true }
        }
        when {
            reconnecting -> Strip(null, stringResource(R.string.connecting_to, name), spin = true)
            !error.isNullOrEmpty() -> Strip(R.drawable.ic_triangle_alert, error ?: "")
            gone -> {}
            row?.state == TermState.CONNECTING -> {
                Strip(null, stringResource(R.string.connecting_to, saved?.address ?: row.name), spin = true)
            }
            row?.state == TermState.FAILED && row.reason.isNotEmpty() -> Strip(R.drawable.ic_triangle_alert, row.reason)
        }
        TerminalBody(core, host.id, id, control, files = false, onReconnect = ::reconnect)
    }
    if (snippets) {
        Sheet({ snippets = false }, stringResource(R.string.snippets), scroll = true) {
            val list = page?.snippets.orEmpty()
            if (list.isEmpty()) {
                Lead(stringResource(R.string.no_snippets))
            }
            list.forEach { snippet ->
                RowItem(snippet.name, sub = snippet.command, subLines = 2, onClick = {
                    control.sendLine(snippet.command)
                    snippets = false
                })
            }
        }
    }
    if (menu) {
        Sheet({ menu = false }) {
            // 同一种连接还有别的视图的：换过去
            row?.way?.views?.firstOrNull { it.id == "web" }?.let {
                MenuRow(R.drawable.ic_globe, it.name) {
                    menu = false
                    onOpen("")
                }
            }
            MenuRow(R.drawable.ic_square, stringResource(if (row?.many == false) R.string.close_connection else R.string.end_terminal_ellipsis), danger = true) {
                menu = false
                ending = true
            }
            ErrorLine(error)
        }
    }
    if (ending) {
        Confirm(
            title = stringResource(if (row?.many == false) R.string.close_connection else R.string.end_terminal_title),
            body = if (row?.way?.id.isNullOrEmpty()) {
                stringResource(R.string.end_terminal_body, row?.name ?: "", row?.label ?: "")
            } else {
                stringResource(R.string.end_remote_body, row.name, row.label)
            },
            action = stringResource(R.string.end),
            onDismiss = { ending = false },
        ) {
            ending = false
            scope.launch {
                call { core.endSession(host.id, id) }.fold({ onBack() }, {
                    error = it.reason()
                    menu = true
                })
            }
        }
    }
}

/** kuaid 替 ssh 问的话：首次连接核对主机密钥，要密码、口令时输入。`home` 是发起连接的主机。 */
@Composable
fun PromptSheet(prompt: PromptView, home: String, onAnswer: (String?) -> Unit) {
    val p = kuai
    if (prompt.kind == PromptKind.HOST_KEY) {
        Sheet({ onAnswer(null) }, stringResource(R.string.confirm_host_key), scroll = true) {
            SheetText(stringResource(R.string.host_key_first, prompt.host))
            if (prompt.keyType.isNotEmpty()) Field(stringResource(R.string.key_type), prompt.keyType)
            Field(stringResource(R.string.fingerprint), prompt.fingerprint, mono = true)
            Lead(stringResource(R.string.host_key_note, home), Modifier.padding(top = 8.dp))
            Btns {
                Btn(stringResource(R.string.cancel), Modifier.weight(1f)) { onAnswer(null) }
                Btn(stringResource(R.string.trust_connect), Modifier.weight(1f), Kind.MAIN) { onAnswer("yes") }
            }
        }
        return
    }
    var text by remember(prompt.id) { mutableStateOf("") }
    val secret = prompt.kind != PromptKind.TEXT
    val title = when (prompt.kind) {
        PromptKind.PASSWORD -> R.string.password_needed
        PromptKind.PASSPHRASE -> R.string.passphrase_needed
        else -> R.string.input_needed
    }
    Sheet({ onAnswer(null) }, stringResource(title), scroll = true) {
        Column(Modifier.padding(horizontal = EDGE)) {
            if (prompt.of.isNotEmpty()) Text(prompt.of, color = p.mute, fontSize = 15.5.sp, lineHeight = 25.sp)
            if (prompt.prompt.isNotEmpty()) {
                Text(prompt.prompt, color = p.mute, fontSize = 14.sp, lineHeight = 20.sp, fontFamily = FontFamily.Monospace, modifier = Modifier.padding(top = 6.dp))
            }
            // 问的就是上面那句，不另写名称
            Prompted(text, secret) { text = it }
        }
        if (prompt.retry && secret) {
            ErrorLine(stringResource(if (prompt.kind == PromptKind.PASSPHRASE) R.string.wrong_passphrase else R.string.wrong_password))
        }
        Btns {
            Btn(stringResource(R.string.cancel), Modifier.weight(1f)) { onAnswer(null) }
            Btn(stringResource(R.string.ok), Modifier.weight(1f), Kind.MAIN) { onAnswer(text) }
        }
    }
}

@Composable
internal fun Prompted(text: String, secret: Boolean, latin: Boolean = false, onChange: (String) -> Unit) {
    val p = kuai
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    // 原来有字的，光标在最后
    var field by remember { mutableStateOf(TextFieldValue(text, TextRange(text.length))) }
    BasicTextField(
        value = field,
        onValueChange = {
            val changed = it.text != field.text
            field = it
            if (changed) onChange(it.text)
        },
        singleLine = true,
        textStyle = TextStyle(color = p.fg, fontSize = 16.sp),
        cursorBrush = SolidColor(p.fg),
        visualTransformation = if (secret) PasswordVisualTransformation() else VisualTransformation.None,
        keyboardOptions = KeyboardOptions(keyboardType = if (secret) KeyboardType.Password else if (latin) KeyboardType.Uri else KeyboardType.Text, autoCorrectEnabled = false),
        modifier = Modifier.padding(top = 12.dp).fillMaxWidth().focusRequester(focus),
        decorationBox = { inner ->
            Box(Modifier.fillMaxWidth().field(true).heightIn(min = 50.dp).padding(horizontal = 16.dp), contentAlignment = Alignment.CenterStart) { inner() }
        },
    )
}
