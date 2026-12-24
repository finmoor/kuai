package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.DialogProperties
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

/** 首页顶上的标签：会话、任务、远程，插件带来了页面的再加「插件」（分段控件，选中的那块有底色）。「任务」上写要处理
 * 的运行有几次。 */
@Composable
fun HomeTabs(tab: HomeTab, attention: Int, plugins: Boolean, onPick: (HomeTab) -> Unit) {
    val p = kuai
    Row(
        Modifier
            .padding(start = 12.dp, end = 12.dp, top = 2.dp, bottom = 10.dp)
            .fillMaxWidth()
            .clip(RoundedCornerShape(13.dp))
            .background(p.track)
            .padding(3.dp),
        horizontalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        listOfNotNull(
            HomeTab.SESSIONS to R.string.tab_sessions,
            HomeTab.TASKS to R.string.tab_tasks,
            HomeTab.REMOTE to R.string.tab_remote,
            (HomeTab.PLUGINS to R.string.plugins).takeIf { plugins },
        ).forEach { (which, label) ->
            val on = tab == which
            val shape = RoundedCornerShape(10.dp)
            Row(
                Modifier
                    .weight(1f)
                    .heightIn(min = 36.dp)
                    .then(if (on) Modifier.shadow(2.dp, shape) else Modifier)
                    .clip(shape)
                    .background(if (on) p.raised else Color.Transparent)
                    .selectable(selected = on, role = Role.Tab) { onPick(which) },
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.Center,
            ) {
                Text(
                    stringResource(label),
                    color = if (on) p.fg else p.mute,
                    fontSize = 14.5.sp,
                    fontWeight = if (on) FontWeight.SemiBold else FontWeight.Medium,
                    maxLines = 1,
                )
                if (which == HomeTab.TASKS && attention > 0) {
                    Spacer(Modifier.width(6.dp))
                    Text(
                        attention.toString(),
                        color = p.waitText,
                        fontSize = 11.5.sp,
                        fontWeight = FontWeight.SemiBold,
                        modifier = Modifier.clip(RoundedCornerShape(9.dp)).background(p.waitBg).padding(horizontal = 6.dp),
                    )
                }
            }
        }
    }
}

/** 分组颜色（`#rrggbb`），没设的为空。 */
private fun groupColor(hex: String): Color? = runCatching {
    if (hex.length == 7 && hex.startsWith("#")) Color(("ff" + hex.substring(1)).toLong(16)) else null
}.getOrNull()

/** 搜索框里像是要直接连的：`用户@地址`、带点的地址，或者 IPv6。 */
private fun looksLikeAddress(text: String): Boolean {
    val t = halfWidth(text)
    return t.isNotEmpty() && !t.contains(' ') && (t.contains('@') || t.contains('.') || t.contains(':'))
}

/** 首页的「远程」一页：搜索、已打开的终端和网页视图、按分组的主机（自动列出的在最后）、「添加主机」。[onEdit] 是编辑
 * 哪一台。 */
@Composable
internal fun SshHome(
    core: Core,
    host: HostView,
    page: SshPage?,
    modifier: Modifier,
    onOpen: (String, String) -> Unit,
    onAdd: (String) -> Unit,
    onEdit: (String) -> Unit,
) {
    val scope = rememberCoroutineScope()
    var query by rememberSaveable(host.id) { mutableStateOf("") }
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
    Box(modifier) {
        when {
            page == null -> Box(Modifier.fillMaxWidth().padding(top = 64.dp), contentAlignment = Alignment.Center) { Spinner(22.dp) }
            page.groups.isEmpty() && page.open.isEmpty() -> Empty(
                icon = R.drawable.ic_server,
                title = stringResource(R.string.no_hosts),
                body = stringResource(R.string.remote_saved_on, host.name),
            )
            else -> Column(Modifier.fillMaxSize()) {
                Spacer(Modifier.height(8.dp))
                Box(Modifier.wide()) { SearchField(query, stringResource(R.string.ssh_search_hint)) { query = it } }
                SshList(core, host.id, page, query.trim(), opening, error, onOpen, ::open, { info = it }) { onAdd(query.trim()) }
            }
        }
        NewButton(Modifier.align(Alignment.BottomEnd), R.string.add_host) { onAdd(if (looksLikeAddress(query)) query.trim() else "") }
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
    fun SshHostRow.hit() = q.isEmpty() || listOf(name, address, kind).any { it.lowercase().contains(q) || it.contains(typed, ignoreCase = true) }
    val terms = page.open.filter { q.isEmpty() || it.name.lowercase().contains(q) || it.label.lowercase().contains(q) }
    // 没列到主机的来源也在：上面写着为什么、能立即更新
    val groups = page.groups.map { g -> g.copy(hosts = g.hosts.filter { it.hit() }) }.filter { it.hosts.isNotEmpty() || (q.isEmpty() && it.source != null) }
    // 输入的就是某台主机的地址：不再提示「连接 …」
    val known = page.groups.any { g -> g.hosts.any { it.address.equals(typed, true) || it.name.equals(query, true) } }
    // 横屏时内容限宽居中，滑动仍是整个宽度
    BoxWithConstraints(Modifier.fillMaxSize()) {
        LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(horizontal = sideOf(maxWidth))) {
            if (!error.isNullOrEmpty()) {
                item { Text(error, color = p.red, fontSize = 13.5.sp, modifier = Modifier.padding(horizontal = 20.dp, vertical = 4.dp)) }
            }
            if (looksLikeAddress(query) && !known) {
                item {
                    Card {
                        Row(
                            Modifier.fillMaxWidth().heightIn(min = 56.dp).clickable(onClick = onQuick).padding(horizontal = 16.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            Ico(R.drawable.ic_plus, p.accText, size = 20.dp)
                            Text(
                                stringResource(R.string.connect_to, typed),
                                color = p.fg,
                                fontSize = 15.sp,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f),
                            )
                        }
                    }
                }
            }
            if (terms.isNotEmpty()) {
                item(key = "open") {
                    Head(stringResource(R.string.open_terms), null)
                    Card {
                        terms.forEachIndexed { i, row ->
                            if (i > 0) Line()
                            TermLine(row) { onView(row.host, row.id) }
                        }
                    }
                }
            }
            items(groups, key = { "g:" + it.id }) { group ->
                val color = groupColor(group.color)
                val source = group.source
                if (source != null) SourceHead(core, host, source) else Head(group.name, color)
                if (group.hosts.isNotEmpty()) {
                    Card {
                        group.hosts.forEachIndexed { i, row ->
                            if (i > 0) Line()
                            // 缺插件的、手机上打不开的：点了看为什么
                            HostLine(row, color, busy = opening == row.id, onInfo = { onInfo(row.id) }) {
                                if (row.way.views.isEmpty()) onInfo(row.id) else onOpen(row.id)
                            }
                        }
                    }
                }
            }
            if (q.isNotEmpty() && terms.isEmpty() && groups.isEmpty() && !looksLikeAddress(query)) {
                item {
                    Text(
                        stringResource(R.string.no_match_hosts),
                        color = p.mute,
                        fontSize = 14.5.sp,
                        textAlign = TextAlign.Center,
                        modifier = Modifier.fillMaxWidth().padding(vertical = 48.dp),
                    )
                }
            }
            item { Spacer(Modifier.height(96.dp).navigationBarsPadding()) }
        }
    }
}

/** 分组标题：有颜色的前面一个小方块；名字为空（只有未分组的主机）时只留间距。 */
@Composable
private fun Head(text: String, color: Color?) {
    if (text.isEmpty()) {
        Spacer(Modifier.height(12.dp))
        return
    }
    Row(
        Modifier.fillMaxWidth().padding(start = 20.dp, end = 20.dp, top = 20.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (color != null) Box(Modifier.size(8.dp).background(color, RoundedCornerShape(2.dp)))
        Text(text, color = kuai.mute, fontSize = 13.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

@Composable
private fun Card(content: @Composable () -> Unit) {
    Column(
        Modifier
            .padding(horizontal = 12.dp)
            .fillMaxWidth()
            .clip(RoundedCornerShape(20.dp))
            .background(kuai.surf),
    ) { content() }
}

@Composable
private fun Line() {
    Box(Modifier.fillMaxWidth().padding(start = 66.dp).height(1.dp).background(kuai.line))
}

@Composable
private fun stateWord(state: TermState): Pair<String, Color> {
    val p = kuai
    return when (state) {
        TermState.CONNECTED -> stringResource(R.string.host_connected) to p.green
        TermState.CONNECTING -> stringResource(R.string.host_connecting) to p.mute
        TermState.FAILED -> stringResource(R.string.connection_failed) to p.red
        TermState.LOST -> stringResource(R.string.connection_lost) to p.mute
        TermState.UNKNOWN -> stringResource(R.string.status_unknown) to p.mute
    }
}

@Composable
private fun TermLine(row: SshTermRow, onClick: () -> Unit) {
    val p = kuai
    Row(
        Modifier.fillMaxWidth().heightIn(min = 66.dp).clickable(onClick = onClick).padding(horizontal = 14.dp, vertical = 11.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Box(Modifier.size(40.dp).background(p.high, RoundedCornerShape(12.dp)), contentAlignment = Alignment.Center) {
            if (row.view == "web") WayIcon(row.way.id, row.way.icon, p.mute, 20.dp) else Ico(R.drawable.ic_terminal, p.mute, size = 20.dp)
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(1.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                // 名字长了省略，「终端 N」和右边的状态一直看得见
                Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically) {
                    Text(
                        row.name,
                        color = p.fg,
                        fontSize = 15.5.sp,
                        fontWeight = FontWeight.Medium,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                    Spacer(Modifier.width(6.dp))
                    Text(row.label, color = p.mute, fontSize = 13.sp, maxLines = 1)
                }
                Spacer(Modifier.width(8.dp))
                val (word, color) = stateWord(row.state)
                if (row.state == TermState.CONNECTING) Spinner(13.dp) else Text(word, color = color, fontSize = 12.5.sp, maxLines = 1)
            }
            val sub = if (row.state == TermState.FAILED && row.reason.isNotEmpty()) row.reason else row.preview
            if (sub.isNotEmpty()) {
                Text(sub, color = p.mute, fontSize = 13.sp, fontFamily = FontFamily.Monospace, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
    }
}

@Composable
private fun HostLine(row: SshHostRow, color: Color?, busy: Boolean, onInfo: () -> Unit, onClick: () -> Unit) {
    val p = kuai
    val tint = color ?: p.mute
    // 没开着的、手机上打不开的、缺插件的
    val faint = row.off || row.way.views.isEmpty()
    Row(
        Modifier.fillMaxWidth().heightIn(min = 64.dp).clickable(onClick = onClick).padding(start = 14.dp, end = 4.dp, top = 9.dp, bottom = 9.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Box(
            Modifier
                .alpha(if (faint) 0.5f else 1f)
                .size(40.dp)
                .background(if (color != null) tint.copy(alpha = 0.16f) else p.high, RoundedCornerShape(12.dp)),
            contentAlignment = Alignment.Center,
        ) {
            WayIcon(row.way.id, row.way.icon, tint, 20.dp)
        }
        Column(Modifier.weight(1f).alpha(if (faint) 0.55f else 1f), verticalArrangement = Arrangement.spacedBy(1.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(
                    row.name,
                    color = p.fg,
                    fontSize = 15.5.sp,
                    fontWeight = FontWeight.Medium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f, fill = false),
                )
                if (row.route.isNotEmpty()) RouteTag(row.route, row.pinned)
            }
            val more = listOfNotNull(row.kind.ifEmpty { null }, if (row.off) stringResource(R.string.offline) else null).joinToString(" · ")
            // 容器这类的地址就是名字：不写两遍
            val address = row.address.takeIf { it.isNotEmpty() && (it != row.name || more.isEmpty()) }
            Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                if (address != null) {
                    Text(
                        address,
                        color = p.mute,
                        fontSize = 13.sp,
                        fontFamily = FontFamily.Monospace,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                }
                if (more.isNotEmpty()) {
                    Text(if (address == null) more else "· $more", color = p.mute, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
        }
        when {
            busy -> Spinner(16.dp)
            row.connected -> Box(Modifier.size(8.dp).background(p.green, CircleShape))
        }
        ToolButton(R.drawable.ic_info, stringResource(R.string.host_info), tint = p.mute, onClick = onInfo)
    }
}

/** 连接方式的图标：SSH 是自己的，插件的用它带的，没带的画通用的。 */
@Composable
internal fun WayIcon(way: String, svg: String, tint: Color, size: Dp) {
    if (way.isEmpty()) Ico(R.drawable.ic_server, tint, size) else PluginIcon(svg, "connect", tint, size)
}

/** 主机行上的路径标记：经哪台连（路径图标），固定的标图钉。 */
@Composable
private fun RouteTag(text: String, pinned: Boolean) {
    val p = kuai
    Row(
        Modifier.widthIn(max = 120.dp).background(p.high, RoundedCornerShape(6.dp)).padding(horizontal = 6.dp, vertical = 1.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        // 比名字矮，带标记的行和不带的一样高
        Ico(if (pinned) R.drawable.ic_pin else R.drawable.ic_route, p.mute, size = 12.dp)
        Text(text, color = p.mute, fontSize = 12.sp, lineHeight = 15.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

@Composable
private fun ToolButton(icon: Int, label: String, tint: Color = kuai.fg, onClick: () -> Unit) {
    Box(
        Modifier.size(44.dp).clip(CircleShape).clickable(onClick = onClick).semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) {
        Ico(icon, tint, size = 21.dp)
    }
}

@Composable
private fun SheetTitle(text: String) {
    Text(
        text,
        color = kuai.fg,
        fontSize = 18.sp,
        fontWeight = FontWeight.SemiBold,
        maxLines = 2,
        overflow = TextOverflow.Ellipsis,
        modifier = Modifier.padding(start = 20.dp, end = 20.dp, top = 6.dp, bottom = 10.dp),
    )
}

/** 表单里的一个输入框：上面是名称，下面可以有说明。 */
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
) {
    val p = kuai
    Column(modifier.padding(top = 14.dp)) {
        Text(label, color = p.mute, fontSize = 13.sp, modifier = Modifier.padding(start = 4.dp, bottom = 6.dp))
        BasicTextField(
            value = value,
            onValueChange = onChange,
            singleLine = true,
            textStyle = TextStyle(color = p.fg, fontSize = 15.5.sp, fontFamily = if (mono && !secret) FontFamily.Monospace else null),
            cursorBrush = SolidColor(p.accText),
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
                Box(
                    Modifier
                        .fillMaxWidth()
                        .height(50.dp)
                        .clip(RoundedCornerShape(14.dp))
                        .background(p.surf)
                        .padding(horizontal = 14.dp),
                    contentAlignment = Alignment.CenterStart,
                ) {
                    if (value.isEmpty() && hint.isNotEmpty()) {
                        Text(hint, color = p.dim, fontSize = 15.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                    inner()
                }
            },
        )
        if (note != null) Text(note, color = p.mute, fontSize = 12.5.sp, modifier = Modifier.padding(start = 4.dp, top = 6.dp))
    }
}

/** 占满一行的主按钮，忙着时转圈。 */
@Composable
internal fun WideButton(text: String, enabled: Boolean, busy: Boolean, onClick: () -> Unit) {
    val p = kuai
    Box(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 52.dp)
            .clip(RoundedCornerShape(16.dp))
            .background(if (enabled) Brush.verticalGradient(listOf(p.accHigh, p.accFill)) else SolidColor(p.surf))
            .clickable(enabled = enabled && !busy, onClick = onClick)
            .padding(horizontal = 12.dp, vertical = 8.dp),
        contentAlignment = Alignment.Center,
    ) {
        if (busy) {
            Spinner(18.dp)
        } else {
            Text(text, color = if (enabled) p.onAcc else p.dim, fontSize = 16.sp, fontWeight = FontWeight.SemiBold, textAlign = TextAlign.Center)
        }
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
        TitleBar(name, row?.let { stringResource(R.string.ssh_term_sub, it.label, via) }, onBack) {
            ToolButton(R.drawable.ic_zap, stringResource(R.string.snippets)) { snippets = true }
            ToolButton(R.drawable.ic_ellipsis_vertical, stringResource(R.string.more)) { menu = true }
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
        Sheet({ snippets = false }) {
            SheetTitle(stringResource(R.string.snippets))
            val list = page?.snippets.orEmpty()
            if (list.isEmpty()) {
                Text(
                    stringResource(R.string.no_snippets),
                    color = p.mute,
                    fontSize = 14.5.sp,
                    modifier = Modifier.padding(start = 20.dp, end = 20.dp, top = 4.dp, bottom = 16.dp),
                )
            }
            list.forEach { snippet ->
                Row(
                    Modifier
                        .fillMaxWidth()
                        .heightIn(min = 60.dp)
                        .clickable {
                            control.sendLine(snippet.command)
                            snippets = false
                        }
                        .padding(horizontal = 18.dp, vertical = 9.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(14.dp),
                ) {
                    Ico(R.drawable.ic_zap, p.mute, size = 22.dp)
                    Column(Modifier.weight(1f)) {
                        Text(snippet.name, color = p.fg, fontSize = 16.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        Text(
                            snippet.command,
                            color = p.mute,
                            fontSize = 13.sp,
                            fontFamily = FontFamily.Monospace,
                            maxLines = 2,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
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
fun PromptDialog(prompt: PromptView, home: String, onAnswer: (String?) -> Unit) {
    val p = kuai
    val properties = DialogProperties(dismissOnClickOutside = false)
    if (prompt.kind == PromptKind.HOST_KEY) {
        AlertDialog(
            onDismissRequest = { onAnswer(null) },
            properties = properties,
            containerColor = p.raised,
            title = { Text(stringResource(R.string.confirm_host_key), color = p.fg, fontSize = 18.sp) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Text(stringResource(R.string.host_key_first, prompt.host), color = p.fg, fontSize = 15.sp)
                    Column(
                        Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(p.bg).padding(12.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        if (prompt.keyType.isNotEmpty()) {
                            Column {
                                Text(stringResource(R.string.key_type), color = p.mute, fontSize = 12.5.sp)
                                Text(prompt.keyType, color = p.fg, fontSize = 14.sp)
                            }
                        }
                        Column {
                            Text(stringResource(R.string.fingerprint), color = p.mute, fontSize = 12.5.sp)
                            Text(prompt.fingerprint, color = p.fg, fontSize = 13.5.sp, fontFamily = FontFamily.Monospace)
                        }
                    }
                    Text(stringResource(R.string.host_key_note, home), color = p.mute, fontSize = 13.sp)
                }
            },
            confirmButton = { TextButton(onClick = { onAnswer("yes") }) { Text(stringResource(R.string.trust_connect), color = p.accText) } },
            dismissButton = { TextButton(onClick = { onAnswer(null) }) { Text(stringResource(R.string.cancel), color = p.fg) } },
        )
        return
    }
    var text by remember(prompt.id) { mutableStateOf("") }
    val secret = prompt.kind != PromptKind.TEXT
    val title = when (prompt.kind) {
        PromptKind.PASSWORD -> R.string.password_needed
        PromptKind.PASSPHRASE -> R.string.passphrase_needed
        else -> R.string.input_needed
    }
    AlertDialog(
        onDismissRequest = { onAnswer(null) },
        properties = properties,
        containerColor = p.raised,
        title = { Text(stringResource(title), color = p.fg, fontSize = 18.sp) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                if (prompt.of.isNotEmpty()) Text(prompt.of, color = p.fg, fontSize = 15.sp)
                if (prompt.prompt.isNotEmpty()) {
                    Text(prompt.prompt, color = p.mute, fontSize = 13.5.sp, fontFamily = FontFamily.Monospace)
                }
                if (prompt.retry && secret) {
                    val again = if (prompt.kind == PromptKind.PASSPHRASE) R.string.wrong_passphrase else R.string.wrong_password
                    Text(stringResource(again), color = p.red, fontSize = 13.sp)
                }
                BasicTextField(
                    value = text,
                    onValueChange = { text = it },
                    singleLine = true,
                    textStyle = TextStyle(color = p.fg, fontSize = 15.5.sp),
                    cursorBrush = SolidColor(p.accText),
                    visualTransformation = if (secret) PasswordVisualTransformation() else VisualTransformation.None,
                    keyboardOptions = KeyboardOptions(
                        keyboardType = if (secret) KeyboardType.Password else KeyboardType.Text,
                        autoCorrectEnabled = false,
                    ),
                    modifier = Modifier
                        .fillMaxWidth()
                        .border(1.dp, p.line, RoundedCornerShape(12.dp))
                        .background(p.bg, RoundedCornerShape(12.dp))
                        .padding(horizontal = 12.dp, vertical = 13.dp),
                )
            }
        },
        confirmButton = { TextButton(onClick = { onAnswer(text) }) { Text(stringResource(R.string.ok), color = p.accText) } },
        dismissButton = { TextButton(onClick = { onAnswer(null) }) { Text(stringResource(R.string.cancel), color = p.fg) } },
    )
}
