package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.EnableAsk
import io.github.finmoor.kuai.core.FieldFrom
import io.github.finmoor.kuai.core.GroupOption
import io.github.finmoor.kuai.core.HostStatus
import io.github.finmoor.kuai.core.HostView
import io.github.finmoor.kuai.core.SourceView
import io.github.finmoor.kuai.core.SshHostDetail
import io.github.finmoor.kuai.core.SshPage
import io.github.finmoor.kuai.front.RemoteLack
import io.github.finmoor.kuai.front.RemoteRow
import io.github.finmoor.kuai.front.RemoteSource
import io.github.finmoor.kuai.front.TermState
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

// 「远程」页的主机详情、自动列出的来源、打开着的网页视图。列表、终端见 Ssh.kt，添加、编辑见 RemoteForm.kt。

/** `插件/编号` 的字段去问谁：`kind` 是哪一样，`saved` 是改的那一份。 */
internal fun fieldsOf(kind: String, key: String, saved: String) =
    FieldFrom(key.substringBefore('/'), "$kind/" + key.substringAfter('/'), saved)

/** 去处理缺的插件：`install` 到插件库里它的介绍，`enable` 先确认再启用（随 Kuai 提供的不用确认）。[done] 是关掉、启用好了，
 *  或者没启用成的原因。 */
@Composable
internal fun MendPlugin(core: Core, host: String, name: String, action: String, done: (String?) -> Unit) {
    val scope = rememberCoroutineScope()
    var ask by remember { mutableStateOf<EnableAsk?>(null) }
    if (action == "enable") {
        suspend fun enable(now: EnableAsk) = done(call { core.pluginEnable(host, name, now.digest) }.exceptionOrNull()?.reason())
        LaunchedEffect(name) {
            val list = call { core.plugins(host) }.getOrElse { return@LaunchedEffect done(it.reason()) }
            val now = list.plugins.firstOrNull { it.name == name }?.enable
            when {
                now == null -> done(null)
                now.asks -> ask = now
                else -> enable(now)
            }
        }
        ask?.let { now ->
            Confirm(now.title, now.body, stringResource(R.string.enable), danger = false, onDismiss = { done(null) }) {
                ask = null
                scope.launch { enable(now) }
            }
        }
        return
    }
    FullPage({ done(null) }) { PluginsScreen(core, host, open = name) { done(null) } }
}

/** 主机详情：打开、编辑，自动列出的能另存；缺插件的去装、去启用，手机上打不开的写去哪开。连着的 SSH 主机有「负载」，
 * 点了看全部。 */
@Composable
internal fun RemoteHostSheet(
    core: Core,
    host: String,
    id: String,
    connected: Boolean,
    groups: List<GroupOption>,
    onDismiss: () -> Unit,
    onEdit: () -> Unit,
    onOpen: () -> Unit,
) {
    var detail by remember { mutableStateOf<SshHostDetail?>(null) }
    var lack by remember { mutableStateOf<RemoteLack?>(null) }
    var whole by remember { mutableStateOf(false) }
    var mending by remember { mutableStateOf(false) }
    var keeping by remember { mutableStateOf(false) }
    var marking by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    var error by remember { mutableStateOf<String?>(null) }
    // 装上、启用了插件：重新读一次
    var round by remember { mutableIntStateOf(0) }
    LaunchedEffect(id, connected, round) {
        detail = call { core.sshHostDetail(host, id) }.getOrNull()
        val way = detail?.way
        lack = if (way == null || way.missing.isEmpty()) null else call { core.remoteLack(host, way.missing, way.id) }.getOrNull()
        // 刚启用的，它带来的东西稍后才到
        if (lack?.text?.isEmpty() == true) {
            delay(1000)
            round++
        }
    }
    val name = detail?.name.orEmpty()
    val plain = detail?.way?.id?.isEmpty() == true
    // 占用最多的进程打开了全部才读
    val load = rememberLoad("$host/$id", on = connected && plain, more = whole) { core.watchSsh(host, id, name, whole, it) }
    val none by load.none.collectAsState()
    if (whole) FullPage({ whole = false }) { LoadScreen(stringResource(R.string.load), name, connected, load) { whole = false } }
    Sheet(onDismiss, detail?.name.orEmpty()) {
        val d = detail
        if (d == null) {
            Box(Modifier.fillMaxWidth().padding(32.dp), contentAlignment = Alignment.Center) { Sticks(34.dp) }
            return@Sheet
        }
        val way = d.way
        val web = way.views.firstOrNull()?.id == "web"
        Column(Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState())) {
            val fix = lack
            val open = Modifier.padding(start = EDGE, end = EDGE, bottom = 12.dp)
            when {
                way.views.isNotEmpty() -> Btn(stringResource(if (web) R.string.open else R.string.open_terminal), open, Kind.MAIN, wide = true, onClick = onOpen)
                fix != null && fix.action.isNotEmpty() -> Btn(fix.button, open, Kind.MAIN, wide = true, busy = mending && fix.action == "enable") { mending = true }
            }
            val why = way.refuse.ifEmpty { lack?.text.orEmpty() }
            if (why.isNotEmpty()) Lead(why)
            ErrorLine(error)
            if (way.missing.isEmpty() && way.refuse.isEmpty()) {
                Field(stringResource(R.string.status), if (d.live > 0u) stringResource(R.string.host_connected) else d.state)
            }
            d.rows.forEach { row ->
                val field = row.secret
                if (field != null) {
                    SecretLine(core, host, id, row, field)
                } else if (row.pick) {
                    SystemLine(row) { marking = true }
                } else {
                    Field(row.name, row.value, note = row.from.ifEmpty { null }?.let { stringResource(R.string.value_from, it) })
                }
            }
            if (connected && plain && !none) {
                val info by load.info.collectAsState()
                SectionLabel(stringResource(R.string.load), info?.brief ?: "")
                LoadCard(load) { whole = true }
            }
            if (d.source.isNotEmpty()) {
                MenuSep()
                MenuRow(R.drawable.ic_plus, stringResource(R.string.keep_host_ellipsis)) { keeping = true }
            } else if (way.missing.isEmpty()) {
                MenuSep()
                MenuRow(R.drawable.ic_pen, stringResource(R.string.edit_ellipsis), onClick = onEdit)
            }
        }
    }
    if (mending) {
        MendPlugin(core, host, detail?.way?.missing.orEmpty(), lack?.action.orEmpty()) {
            mending = false
            error = it
            round++
        }
    }
    detail?.takeIf { marking }?.let { d ->
        PickSheet(d.rows.firstOrNull { it.pick }?.name.orEmpty(), { marking = false }) {
            d.marks.forEachIndexed { at, one ->
                val plain = one.id.isEmpty() || one.id == "none"
                if (at > 0 && one.id == "none") MenuSep()
                PickLine(one.name, one.on, icon = if (plain) null else ({ OsBox(one.id, 26.dp) })) {
                    marking = false
                    scope.launch {
                        call { core.sshMark(host, id, one.id) }.fold({ error = null }) { error = it.reason() }
                        round++
                    }
                }
                if (one.id.isEmpty()) MenuSep()
            }
        }
    }
    detail?.takeIf { keeping }?.let { d ->
        KeepSheet(core, host, d, groups, onDismiss = { keeping = false }) {
            keeping = false
            onDismiss()
        }
    }
}

/** 详情里的「系统」：点了手动选标志。 */
@Composable
private fun SystemLine(row: RemoteRow, onClick: () -> Unit) {
    val p = kuai
    Row(
        Modifier.fillMaxWidth().rowTap(onClick = onClick).padding(horizontal = EDGE, vertical = 5.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(row.name, color = p.mute, fontSize = 14.5.sp, lineHeight = 23.sp, modifier = Modifier.width(84.dp))
        Text(row.value, color = p.fg, fontSize = 15.5.sp, lineHeight = 23.sp, modifier = Modifier.weight(1f, fill = false).padding(start = 14.dp, end = 6.dp))
        Ico(R.drawable.ic_chevron_down, p.mute, 16.dp)
    }
}

/** 详情里存着的密码：点「显示」才向主机读，「复制」不用先显示。 */
@Composable
private fun SecretLine(core: Core, host: String, id: String, row: RemoteRow, field: String) {
    val p = kuai
    val scope = rememberCoroutineScope()
    val clipboard = LocalClipboard.current
    var text by remember { mutableStateOf<String?>(null) }
    var why by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    fun read(then: suspend (String) -> Unit) {
        if (busy) return
        busy = true
        why = null
        scope.launch {
            call { core.sshSecretShow(host, id, field) }.fold({ then(it) }) {
                text = null
                why = it.reason()
            }
            busy = false
        }
    }
    Row(Modifier.fillMaxWidth().padding(start = EDGE, end = 12.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(row.name, color = p.mute, fontSize = 14.5.sp, lineHeight = 23.sp, modifier = Modifier.width(84.dp))
        val plain = why == null && text != null
        Text(
            why ?: text ?: row.value,
            color = if (why != null) p.bad else p.fg,
            fontSize = 15.5.sp,
            lineHeight = 23.sp,
            fontFamily = if (plain) FontFamily.Monospace else null,
            modifier = Modifier.weight(1f).padding(start = 14.dp),
        )
        val shown = text != null
        FieldButton(
            if (shown) R.drawable.ic_eye_off else R.drawable.ic_eye,
            stringResource(if (shown) R.string.hide_password else R.string.show_password),
        ) { if (shown) text = null else read { text = it } }
        FieldButton(R.drawable.ic_copy, stringResource(R.string.copy)) { read { clipboard.putSecret(it) } }
    }
}

/** 自动列出的一台另存一份：以后自己改，来源的变化不再跟着。 */
@Composable
private fun KeepSheet(core: Core, host: String, from: SshHostDetail, groups: List<GroupOption>, onDismiss: () -> Unit, onDone: () -> Unit) {
    val scope = rememberCoroutineScope()
    var name by remember { mutableStateOf(from.name) }
    var group by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    Sheet(onDismiss, stringResource(R.string.keep_host)) {
        Column(Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState()).padding(horizontal = EDGE)) {
            Text(stringResource(R.string.keep_host_body, from.name, from.source), color = kuai.mute, fontSize = 15.5.sp, lineHeight = 25.sp)
            FormField(stringResource(R.string.name), name, { name = it }, mono = false)
            GroupPick(groups, group) { group = it }
        }
        ErrorLine(error)
        Btns {
            Btn(stringResource(R.string.save), Modifier.weight(1f), Kind.MAIN, enabled = name.isNotBlank(), busy = busy) {
                busy = true
                scope.launch {
                    call { core.remoteKeep(host, from.id, name, group) }.fold({ onDone() }) { error = it.reason() }
                    busy = false
                }
            }
        }
    }
}

// ---------- 自动列出的来源 ----------

/** 自动列出的一段的标题：什么时候更新的、立即更新、来源设置；上次没更新成的下面写原因。 */
@Composable
internal fun SourceHead(core: Core, host: String, source: RemoteSource, first: Boolean) {
    val scope = rememberCoroutineScope()
    var view by remember(source.id) { mutableStateOf<SourceView?>(null) }
    var busy by remember(source.id) { mutableStateOf(false) }
    var error by remember(source.id) { mutableStateOf<String?>(null) }
    var setting by remember(source.id) { mutableStateOf(false) }
    // 名单变了（定时列的）、过了一分钟都再读一次
    LaunchedEffect(source) {
        while (true) {
            call { core.remoteSource(host, source.id, refresh = false) }.onSuccess { view = it }
            delay(60_000)
        }
    }
    fun refresh() {
        if (busy) return
        busy = true
        error = null
        scope.launch {
            call { core.remoteSource(host, source.id, refresh = true) }.fold({ view = it }) { error = it.reason() }
            busy = false
        }
    }
    val now = source.pending || busy
    val said = if (now) stringResource(R.string.updating) else view?.`when`.orEmpty()
    SectionLabel(source.name, said, first = first) {
        Row(Modifier.offset(x = 9.dp)) {
            RoundButton(R.drawable.ic_refresh_cw, stringResource(R.string.update_now), kind = Round.BARE, size = 36.dp, iconSize = 17.dp, busy = now, onClick = ::refresh)
            RoundButton(R.drawable.ic_settings, stringResource(R.string.source_settings), kind = Round.BARE, size = 36.dp, iconSize = 17.dp, enabled = view != null) { setting = true }
        }
    }
    val trouble = error ?: view?.trouble.orEmpty()
    if (trouble.isNotEmpty() && !now) {
        Notice(R.drawable.ic_triangle_alert, trouble) {
            TextLink(stringResource(R.string.retry), onClick = ::refresh)
        }
    }
    view?.takeIf { setting }?.let { SourceSheet(core, host, source.id, it, onDismiss = { setting = false }) { setting = false } }
}

/** 不在「远程」页打开来源的设置：先读出来。 */
@Composable
internal fun SourceSettings(core: Core, host: String, source: String, onDone: () -> Unit) {
    var view by remember(source) { mutableStateOf<SourceView?>(null) }
    var error by remember(source) { mutableStateOf<String?>(null) }
    LaunchedEffect(source) {
        call { core.remoteSource(host, source, refresh = false) }.fold({ view = it }) { error = it.reason() }
    }
    val opened = view
    if (opened != null) return SourceSheet(core, host, source, opened, onDismiss = onDone, onSaved = onDone)
    error?.let { Sheet(onDone) { ErrorLine(it) } }
}

/** 来源的设置：插件要填的在前，它列的用 SSH 连的再填默认的用户名、密钥。存下以后主机马上再列一次。 */
@Composable
private fun SourceSheet(core: Core, host: String, source: String, opened: SourceView, onDismiss: () -> Unit, onSaved: () -> Unit) {
    val scope = rememberCoroutineScope()
    // 开着的时候定时又列了一次：照打开时的
    val view = remember { opened }
    val form = view.form
    var typed by remember { mutableStateOf(typedOf(form.cells)) }
    var user by remember { mutableStateOf(form.user) }
    var key by remember { mutableStateOf(form.key) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val side = remember { FormSide(core, host, fieldsOf("hosts", source, source), refs = true, latin = true) }
    Sheet(onDismiss, form.title) {
        Column(Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState()).padding(horizontal = EDGE)) {
            PluginForm(form.cells, typed, side = side) {
                typed = it
                error = null
            }
            if (form.login) {
                FormField(stringResource(R.string.default_user), user, { user = it.trim() }, hint = view.hints.user)
                val none = view.hints.key
                PickField(stringResource(R.string.default_key), listOf("" to none) + view.keys.map { it.id to it.name }, key) { key = it }
            }
        }
        ErrorLine(error)
        Btns {
            Btn(stringResource(R.string.save), Modifier.weight(1f), Kind.MAIN, busy = busy) {
                busy = true
                scope.launch {
                    call { core.remoteSourceSave(host, source, typed, user, key) }.fold({ onSaved() }) { error = it.reason() }
                    busy = false
                }
            }
        }
    }
}

// ---------- 网页视图 ----------

/**
 * 主机 `id` 的网页视图（如远程桌面）铺满一屏。返回首页还开着，在「已打开」里；和主机断过、在后台放下了的，回到这一页再
 * 打开。插件说断开了、网页还在的不盖：写原因、重新连接归网页自己。
 */
@Composable
internal fun RemoteWebScreen(
    core: Core,
    host: HostView,
    id: String,
    page: SshPage?,
    onBack: () -> Unit,
    onEdit: () -> Unit,
    onTerm: (String) -> Unit,
) {
    HideStatusBar()
    BackHandler(onBack = onBack)
    val p = kuai
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    val live = host.status is HostStatus.Connected
    val row = page?.groups?.firstNotNullOfOrNull { group -> group.hosts.firstOrNull { it.id == id } }
    val web = page?.webs?.firstOrNull { it.host == id }
    var closing by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    var turn by remember { mutableIntStateOf(0) }
    var url by remember { mutableStateOf("") }
    var menu by remember { mutableStateOf(false) }
    val keys = remember { WebKeys() }
    val asleep = web == null || web.idle
    LaunchedEffect(live, asleep) {
        if (live && asleep && !closing) call { core.remoteOpen(host.id, id, "web") }.onFailure { error = it.reason() }
    }
    fun again() {
        error = null
        scope.launch { call { core.remoteRetry(host.id, id) }.onFailure { error = it.reason() } }
    }
    fun close() {
        closing = true
        onBack()
        // 离开以后再关：还在这一页的话见它没了会再打开
        core.remoteClose(host.id, id)
    }
    val name = row?.name.orEmpty()
    val port = web?.web?.port?.toInt() ?: 0
    val shown = live && web != null && (web.state == TermState.CONNECTED || (web.state == TermState.LOST && port > 0))
    Column(
        Modifier
            .fillMaxSize()
            .background(p.bg)
            .statusBarsPadding()
            .windowInsetsPadding(WindowInsets.navigationBars.union(WindowInsets.ime)),
    ) {
        TopBar(name, onBack, sub = listOfNotNull(row?.look?.way, row?.address).filter { it.isNotEmpty() }.joinToString(" · ")) {
            if (shown) {
                BarButton(R.drawable.ic_keyboard, stringResource(R.string.show_keyboard)) { keys.show() }
                BarButton(R.drawable.ic_refresh_cw, stringResource(R.string.reload)) { turn++ }
            }
            BarButton(R.drawable.ic_ellipsis, stringResource(R.string.more)) { menu = true }
        }
        Box(Modifier.weight(1f).fillMaxWidth()) {
            val again = stringResource(R.string.reconnect) to ::again
            val shut = stringResource(R.string.close) to ::close
            val state = web?.state
            when {
                shown -> PluginWeb(core, host.id, web.view, web.web!!, turn, { url = it }, keys) { turn++ }
                !live -> Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { Waiting(stringResource(R.string.connecting_to, host.name)) }
                error != null -> ViewNotes(R.drawable.ic_cloud_off, stringResource(R.string.unreachable_title, name), error.orEmpty(), listOf(again, shut))
                state == TermState.FAILED -> ViewNotes(
                    R.drawable.ic_cloud_off,
                    stringResource(R.string.unreachable_title, name),
                    web.reason,
                    buildList {
                        add(stringResource(R.string.retry) to ::again)
                        if (row?.found == false) add(stringResource(R.string.edit_ellipsis) to onEdit)
                    },
                )
                state == TermState.LOST && !web.idle -> ViewNotes(R.drawable.ic_unplug, stringResource(R.string.connection_lost), web.reason, listOf(again, shut))
                else -> Column(
                    Modifier.align(Alignment.Center).padding(horizontal = 32.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Sticks(34.dp)
                    Text(stringResource(R.string.connecting_to, row?.address?.ifEmpty { name } ?: name), color = p.fg, fontSize = 19.sp, lineHeight = 28.sp, fontWeight = FontWeight.SemiBold, textAlign = TextAlign.Center)
                    if (!web?.note.isNullOrEmpty()) Text(web.note, color = p.mute, fontSize = 14.5.sp, lineHeight = 23.sp, textAlign = TextAlign.Center)
                    TextLink(stringResource(R.string.cancel), onClick = ::close)
                }
            }
        }
    }
    if (menu) {
        Sheet({ menu = false }) {
            // 同一种连接还有终端的
            row?.way?.views?.firstOrNull { it.id == "terminal" }?.let {
                MenuRow(R.drawable.ic_terminal, it.name) {
                    menu = false
                    scope.launch { call { core.remoteOpen(host.id, id, "terminal") }.fold({ got -> onTerm(got.term) }) { why -> error = why.reason() } }
                }
            }
            if (url.isNotEmpty()) {
                MenuRow(R.drawable.ic_external_link, stringResource(R.string.open_in_browser)) {
                    menu = false
                    openUrl(context, url)
                }
            }
            MenuRow(R.drawable.ic_x, stringResource(R.string.close_connection), danger = true) {
                menu = false
                close()
            }
        }
    }
}

/** 一样只能选的：上面是名称，点开选；`options` 是编号和名字。 */
@Composable
internal fun PickField(label: String, options: List<Pair<String, String>>, value: String, subs: Map<String, String> = emptyMap(), onPick: (String) -> Unit) {
    val p = kuai
    var open by remember { mutableStateOf(false) }
    Column(Modifier.padding(top = 14.dp)) {
        FieldName(label)
        Row(
            Modifier
                .fillMaxWidth()
                .field()
                .clickable { open = true }
                .heightIn(min = 50.dp)
                .padding(start = 16.dp, end = 14.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                options.firstOrNull { it.first == value }?.second ?: options.firstOrNull()?.second.orEmpty(),
                color = p.fg,
                fontSize = 16.sp,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            Ico(R.drawable.ic_chevron_down, p.dim, size = 16.dp)
        }
    }
    if (open) {
        PickSheet(label, onDismiss = { open = false }) {
            options.forEach { (id, name) ->
                PickLine(name, on = id == value, sub = subs[id].orEmpty()) {
                    open = false
                    onPick(id)
                }
            }
        }
    }
}

/** 选分组；一个分组都没有的不画。 */
@Composable
internal fun GroupPick(groups: List<GroupOption>, value: String, onPick: (String) -> Unit) {
    if (groups.isEmpty()) return
    PickField(stringResource(R.string.group), listOf("" to stringResource(R.string.no_group)) + groups.map { it.id to it.name }, value, onPick = onPick)
}
