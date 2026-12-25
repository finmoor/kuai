package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.HostStatus
import io.github.finmoor.kuai.core.HostView
import io.github.finmoor.kuai.core.RemoteDraft
import io.github.finmoor.kuai.core.RemoteOpened
import io.github.finmoor.kuai.core.RemoteRun
import io.github.finmoor.kuai.core.RemoteTried
import io.github.finmoor.kuai.core.SshFormView
import io.github.finmoor.kuai.core.SshHints
import io.github.finmoor.kuai.core.SshPage
import io.github.finmoor.kuai.core.splitAddress
import io.github.finmoor.kuai.front.FormCell
import io.github.finmoor.kuai.front.RemoteFormView
import io.github.finmoor.kuai.front.RemoteWay
import kotlinx.coroutines.launch

/** 中文输入法打出的全角符号（「。」「：」「＠」等）换成半角，去掉首尾空白。交的时候才换：边打边换，拼音输入法接下来的
 * 字会插错地方。 */
internal fun halfWidth(text: String): String =
    java.text.Normalizer.normalize(text, java.text.Normalizer.Form.NFKC).replace('。', '.').trim()

/** 各种连接方式都有的几样：改选时带过去。 */
private data class Carry(
    val address: String = "",
    val port: String = "",
    val user: String = "",
    val name: String = "",
    val group: String = "",
    val jump: String = "",
    val note: String = "",
)

private val CarrySaver = listSaver<Carry, String>(
    save = { listOf(it.address, it.port, it.user, it.name, it.group, it.jump, it.note) },
    restore = { Carry(it[0], it[1], it[2], it[3], it[4], it[5], it[6]) },
)

/** 点着的是哪一样，在忙。 */
private enum class Doing { ADD, KEEP, SAVE, TEST }

/** 插件的字段里和 SSH 共用的两格。 */
private fun shared(cell: FormCell) = cell.kind == "text" && (cell.id == "host" || cell.id == "user")

/**
 * 添加、编辑「远程」页的一台主机：保存在窗口的主机上，由它发起连接。[id] 是空的是添加，最上面选连接方式，改选时地址、
 * 用户名、名称这些带过去；连上了才加进列表并打开，「仍然保存」不连直接存。连接方式是插件的照它声明的字段画。
 * [prefill] 是搜索框里带过来的地址。写到一半离开（点了通知、返回）再回来还在，密码不留；[onSaved] 是没连就存下了。
 */
@Composable
internal fun RemoteFormScreen(
    core: Core,
    host: HostView,
    page: SshPage?,
    id: String,
    prefill: String,
    onClose: () -> Unit,
    onSaved: () -> Unit,
    onOpened: (RemoteOpened) -> Unit,
) {
    BackHandler(onBack = onClose)
    val p = kuai
    val scope = rememberCoroutineScope()
    val live = host.status is HostStatus.Connected
    // 编辑的那台；添加时存下了、还有话要说的，接着编辑它
    var at by rememberSaveable { mutableStateOf(id) }
    var ways by remember { mutableStateOf<List<RemoteWay>>(emptyList()) }
    var way by rememberSaveable { mutableStateOf("") }
    // SSH 的一张：可选的密钥、跳板机也是它给的
    var ssh by remember { mutableStateOf<SshFormView?>(null) }
    var plugs by remember { mutableStateOf<Map<String, RemoteFormView>>(emptyMap()) }
    // 保密的格（方式/格），不留
    val hidden = remember { HashSet<String>() }
    var typed by rememberSaveable(
        stateSaver = listSaver(
            save = { all -> all.flatMap { (way, cells) -> cells.filterKeys { "$way/$it" !in hidden }.flatMap { listOf(way, it.key, it.value) } } },
            restore = { kept -> kept.chunked(3).groupBy({ it[0] }, { it[1] to it[2] }).mapValues { it.value.toMap() } },
        ),
    ) { mutableStateOf<Map<String, Map<String, String>>>(emptyMap()) }
    var carry by rememberSaveable(stateSaver = CarrySaver) {
        val text = halfWidth(prefill)
        val split = splitAddress(text)
        mutableStateOf(if (split == null) Carry(address = text) else Carry(address = split.host, port = split.port, user = split.user))
    }
    var byPassword by rememberSaveable { mutableStateOf(true) }
    var key by rememberSaveable { mutableStateOf("") }
    // 读到过、可能改过了：回来时照写着的，不照主机上的
    var begun by rememberSaveable { mutableStateOf(false) }
    // 密码、私钥口令，写成引用的、要清掉的也在这里
    var secret by remember { mutableStateOf("") }
    // 点「显示」读出来的密码（格 → 原文）：没再改的不算改过
    var seen by remember { mutableStateOf<Map<String, String>>(emptyMap()) }
    var hints by remember { mutableStateOf(SshHints("", "", "", "", "")) }
    // 打开时的样子：只存改过的几样
    var base by remember { mutableStateOf<RemoteDraft?>(null) }
    var doing by remember { mutableStateOf<Doing?>(null) }
    var run by remember { mutableStateOf<RemoteRun?>(null) }
    var failed by remember { mutableStateOf(false) }
    var tested by remember { mutableStateOf<String?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    val plug = plugs[way]
    val ready = if (way.isEmpty()) ssh != null else ssh != null && plug != null
    val form = ssh?.form
    // 存着的对这种登录方式才作数
    val stored = ssh?.stored == true && form?.passwordAuth == byPassword
    // 用的那把密钥（自己选的，没选的用分组给的）设了口令才填口令
    val locked = !byPassword && ssh?.keys?.firstOrNull { it.id == key.ifEmpty { hints.keyId } }?.encrypted == true

    /** 插件的一张里各格写着的。 */
    fun cells(view: RemoteFormView): Map<String, String> {
        val now = typed[way] ?: view.form.typed
        return now + view.cells.filter(::shared).associate { it.id to if (it.id == "host") carry.address else carry.user }
    }

    fun sent(view: RemoteFormView): Map<String, String> {
        val now = cells(view)
        return now + view.cells.filter(::shared).associate { it.id to halfWidth(now[it.id].orEmpty()) }
    }

    fun draft(): RemoteDraft? {
        // 现读：刚读到、刚存下时也在这里算 [base]，那时还没重画
        if (way.isNotEmpty()) {
            val view = plugs[way] ?: return null
            return RemoteDraft.Plug(
                view.form.copy(
                    id = at,
                    typed = sent(view),
                    name = carry.name,
                    group = carry.group,
                    jump = if (view.jump) carry.jump else view.form.jump,
                    note = carry.note,
                ),
            )
        }
        val now = ssh?.form ?: return null
        return RemoteDraft.Ssh(
            now.copy(
                id = at,
                address = halfWidth(carry.address),
                port = carry.port,
                user = halfWidth(carry.user),
                passwordAuth = byPassword,
                key = key,
                name = carry.name,
                group = carry.group,
                jump = carry.jump,
                note = carry.note,
            ),
            if (byPassword || locked) secret else "",
        )
    }
    fun changed(): Boolean {
        val now = draft()
        val from = base
        return from != when {
            now is RemoteDraft.Ssh && now.secret.isNotEmpty() && now.secret == seen["secret"] -> now.copy(secret = "")
            now is RemoteDraft.Plug && from is RemoteDraft.Plug -> {
                val same = now.form.typed.filter { (id, text) -> text.isNotEmpty() && text == seen[id] }.keys
                now.copy(form = now.form.copy(typed = now.form.typed - same + from.form.typed.filterKeys(same::contains)))
            }
            else -> now
        }
    }
    fun quit() {
        run?.cancel()
        run = null
        doing = null
        tested = null
    }
    fun touched() {
        if (doing == Doing.TEST) quit()
        tested = null
        if (!failed) error = null
    }
    LaunchedEffect(way, live) {
        if (!live) return@LaunchedEffect
        if (at.isEmpty()) ways = call { core.remoteWays(host.id) }.getOrDefault(emptyList())
        // 离开的时候连接方式没了（插件停用了）
        if (at.isEmpty() && ways.isNotEmpty() && way.isNotEmpty() && plug == null && ways.none { it.id == way }) {
            way = ""
            return@LaunchedEffect
        }
        call {
            if (ssh == null) {
                // 编辑的那台用什么连，决定画哪一张
                val kind = if (at.isEmpty()) way else core.sshHostDetail(host.id, at)?.way?.id.orEmpty()
                val view = core.sshForm(host.id, if (kind.isEmpty()) at else "")
                val other = if (kind.isEmpty()) null else core.remoteForm(host.id, kind, at)
                Triple(kind, view, other)
            } else if (way.isNotEmpty() && plug == null) {
                Triple(way, null, core.remoteForm(host.id, way, at))
            } else {
                null
            }
        }.fold({ got ->
            val (kind, view, other) = got ?: return@fold
            val kept = typed
            if (other != null) {
                hidden += other.cells.filter { it.kind == "secret" }.map { "$kind/${it.id}" }
                plugs = plugs + (kind to other)
                typed = kept + (kind to other.form.typed)
            }
            if (view == null) {
                // 离开前写过的
                typed = typed + (kind to typed[kind].orEmpty() + kept[kind].orEmpty())
                return@fold
            }
            val mine = Triple(byPassword, key, carry)
            hints = view.hints
            byPassword = view.form.passwordAuth
            key = view.form.key
            way = kind
            if (at.isNotEmpty()) {
                val f = view.form
                carry = if (other == null) {
                    Carry(f.address, f.port, f.user, f.name, f.group, f.jump, f.note)
                } else {
                    val o = other.form
                    Carry(o.typed["host"].orEmpty(), "", o.typed["user"].orEmpty(), o.name, o.group, o.jump, o.note)
                }
            }
            ssh = view
            if (at.isNotEmpty()) base = draft()
            if (begun) {
                byPassword = mine.first
                key = mine.second
                carry = mine.third
                typed = typed + kept.mapValues { (at, cells) -> typed[at].orEmpty() + cells }
            }
            begun = true
        }) { error = it.reason() }
    }
    LaunchedEffect(carry.group, ssh == null) {
        if (ssh != null) call { core.sshHints(host.id, carry.group, at) }.onSuccess { hints = it }
    }
    // 离开时停下还在连的：没连上的不留
    DisposableEffect(Unit) { onDispose { run?.cancel() } }

    fun begin(what: Doing): Boolean {
        if (doing != null) return false
        doing = what
        error = null
        tested = null
        failed = false
        return true
    }
    fun over(it: RemoteTried) {
        tested = (it as? RemoteTried.Passed)?.text
        error = (it as? RemoteTried.Refused)?.reason
        failed = it is RemoteTried.Refused
    }
    fun add() {
        val now = draft() ?: return
        if (!begin(Doing.ADD)) return
        val one = RemoteRun()
        run = one
        scope.launch {
            val done = call { core.remoteAdd(host.id, now, one) }
            if (run !== one) return@launch
            run = null
            doing = null
            // 弹框里取消、没连上都留在表单
            done.fold({
                if (it is RemoteTried.Opened) onOpened(it.opened) else over(it)
            }) { error = it.reason() }
        }
    }
    fun save(what: Doing) {
        val now = draft() ?: return
        if (!begin(what)) return
        scope.launch {
            call { core.remoteSave(host.id, now, base) }.fold({ saved ->
                if (saved.note.isEmpty()) return@fold onSaved()
                // 主机存好了，密码没存上这些：留在这一页说，接着是编辑它
                at = saved.id
                secret = ""
                base = draft()
                error = saved.note
            }) { error = it.reason() }
            doing = null
        }
    }
    fun test() {
        val now = (draft() as? RemoteDraft.Plug)?.form ?: return
        if (!begin(Doing.TEST)) return
        val one = RemoteRun()
        run = one
        scope.launch {
            val done = call { core.remoteTest(host.id, now, one) }
            if (run !== one) return@launch
            run = null
            doing = null
            done.fold(::over) { error = it.reason() }
        }
    }

    Column(
        Modifier
            .fillMaxSize()
            .background(p.bg)
            .statusBarsPadding()
            .windowInsetsPadding(WindowInsets.navigationBars.union(WindowInsets.ime)),
    ) {
        // 横屏打着字：只留正填的那一格
        val tight = headerHidden()
        if (!tight) {
            TopBar(stringResource(if (at.isEmpty()) R.string.add_host else R.string.edit_host), onClose, close = true)
            Strip(R.drawable.ic_server, stringResource(R.string.remote_saved_on, host.name))
        }
        if (!ready) {
            Box(Modifier.weight(1f).fillMaxWidth(), contentAlignment = Alignment.TopCenter) {
                if (error == null) Box(Modifier.padding(top = 64.dp)) { Spinner(22.dp) } else ErrorLine(error)
            }
            return@Column
        }
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState()).wide().padding(horizontal = 16.dp)) {
            if (at.isEmpty() && ways.size > 1) {
                Ways(ways, way) { next ->
                    quit()
                    error = null
                    failed = false
                    // 地址格里写的是一整串的：别的连接方式只要主机名
                    splitAddress(halfWidth(carry.address))?.let { carry = carry.copy(address = it.host, user = it.user.ifEmpty { carry.user }) }
                    way = next
                }
            }
            if (way.isEmpty()) {
                Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    FormField(
                        stringResource(R.string.host_address),
                        carry.address,
                        { next ->
                            // 粘贴进整串 `用户名@地址:端口`、`ssh -p 端口 用户名@地址` 的拆进各格；一个字一个字敲的不拆
                            val split = if (next.length >= carry.address.length + 2) splitAddress(halfWidth(next)) else null
                            carry = if (split == null) {
                                carry.copy(address = next)
                            } else {
                                carry.copy(address = split.host, user = split.user.ifEmpty { carry.user }, port = split.port.ifEmpty { carry.port })
                            }
                            touched()
                        },
                        Modifier.weight(1f),
                        // 经跳板机连（选了的，或分组给的）：写跳板机能访问到的地址
                        hint = stringResource(if (carry.jump.isNotEmpty() || hints.jumpId.isNotEmpty()) R.string.address_hint_jump else R.string.address_hint),
                    )
                    // 刚好放下占位的那几个字：字号大了、换了语言也不截断
                    val portHint = stringResource(R.string.port_hint)
                    val portWide = rememberTextMeasurer().measure(portHint, LocalTextStyle.current.copy(fontSize = 15.sp)).size.width
                    FormField(
                        stringResource(R.string.port),
                        carry.port,
                        {
                            carry = carry.copy(port = it.filter(Char::isDigit).take(5))
                            touched()
                        },
                        Modifier.width(with(LocalDensity.current) { portWide.toDp() + 30.dp }.coerceIn(92.dp, 160.dp)),
                        hint = portHint,
                        number = true,
                    )
                }
                FormField(stringResource(R.string.user_name), carry.user, {
                    carry = carry.copy(user = it)
                    touched()
                }, hint = hints.user)
                Text(
                    stringResource(R.string.sign_in_with),
                    color = p.mute,
                    fontSize = 13.sp,
                    modifier = Modifier.padding(start = 4.dp, top = 14.dp, bottom = 6.dp),
                )
                Segments(listOf(stringResource(R.string.password), stringResource(R.string.key)), if (byPassword) 0 else 1) {
                    byPassword = it == 0
                    touched()
                }
                if (!byPassword) {
                    PickField(stringResource(R.string.key), listOf("" to hints.key) + ssh?.keys.orEmpty().map { it.id to it.name }, key) {
                        key = it
                        touched()
                    }
                }
                if (byPassword || locked) {
                    val cell = FormCell(
                        id = "secret",
                        label = stringResource(if (byPassword) R.string.password else R.string.key_passphrase),
                        kind = "secret",
                        required = false,
                        options = emptyList(),
                        text = "",
                        from = ssh?.from.takeIf { stored },
                        stored = stored,
                        placeholder = stringResource(if (stored) R.string.keep_secret_hint else R.string.password_hint),
                        hint = "",
                        advanced = false,
                        source = false,
                        multiline = false,
                    )
                    val side = remember(at) { FormSide(core, host.id, refs = true, saved = at) { id, text -> seen = seen + (id to text) } }
                    PluginForm(listOf(cell), mapOf("secret" to secret), side = side) {
                        secret = it["secret"].orEmpty()
                        touched()
                    }
                }
            } else if (plug != null) {
                val side = remember(way, at) {
                    FormSide(core, host.id, fieldsOf("connect", way, at), refs = true, latin = true, saved = at) { id, text -> seen = seen + (id to text) }
                }
                PluginForm(plug.cells, cells(plug), side = side) { next ->
                    typed = typed + (way to next)
                    if (plug.cells.any { it.id == "host" && shared(it) }) carry = carry.copy(address = next["host"].orEmpty())
                    if (plug.cells.any { it.id == "user" && shared(it) }) carry = carry.copy(user = next["user"].orEmpty())
                    touched()
                }
            }
            FormField(
                stringResource(R.string.name),
                carry.name,
                { carry = carry.copy(name = it) },
                hint = plug?.nameHint ?: stringResource(R.string.name_hint),
                mono = false,
            )
            GroupPick(page?.groupOptions.orEmpty(), carry.group) { carry = carry.copy(group = it) }
            if (way.isEmpty() || plug?.jump == true) {
                val jumps = ssh?.jumps.orEmpty()
                PickField(
                    stringResource(R.string.jump_host),
                    listOf("" to hints.jump) + jumps.map { it.id to it.name },
                    carry.jump,
                    subs = jumps.associate { it.id to it.address },
                ) {
                    carry = carry.copy(jump = it)
                    touched()
                }
            }
            FormField(stringResource(R.string.note), carry.note, { carry = carry.copy(note = it) }, mono = false)
            Spacer(Modifier.height(16.dp))
        }
        // 结果写在按钮上面：表单比屏幕长，写在里面看不到
        ErrorLine(error)
        tested?.let {
            Text(
                listOf(stringResource(R.string.test_ok), it).filter(String::isNotEmpty).joinToString(" · "),
                color = p.green,
                fontSize = 13.sp,
                modifier = Modifier.fillMaxWidth().padding(horizontal = 18.dp, vertical = 6.dp),
            )
        }
        if (tight) return@Column
        val filled = way.isNotEmpty() || carry.address.isNotBlank()
        val dirty = at.isNotEmpty() && changed()
        Actions(
            listOfNotNull(
                if (doing == Doing.ADD) {
                    { SecondaryButton(stringResource(R.string.cancel), tall = true, onClick = ::quit) }
                } else if (way.isNotEmpty()) {
                    { SecondaryButton(stringResource(R.string.test_connection), busy = doing == Doing.TEST, tall = true, onClick = ::test) }
                } else {
                    null
                },
                if (at.isEmpty() && failed && doing != Doing.ADD) {
                    { SecondaryButton(stringResource(R.string.save_anyway), busy = doing == Doing.KEEP, tall = true) { save(Doing.KEEP) } }
                } else {
                    null
                },
            ),
        ) {
            if (at.isEmpty()) {
                WideButton(stringResource(if (failed) R.string.reconnect else R.string.connect), enabled = filled, busy = doing == Doing.ADD, onClick = ::add)
            } else {
                WideButton(stringResource(R.string.save), enabled = dirty, busy = doing == Doing.SAVE) { save(Doing.SAVE) }
            }
        }
    }
}

/** 连接方式一排：图标和名字，多了换行。 */
@Composable
private fun Ways(ways: List<RemoteWay>, now: String, onPick: (String) -> Unit) {
    val p = kuai
    Text(stringResource(R.string.connect_kind), color = p.mute, fontSize = 13.sp, modifier = Modifier.padding(start = 4.dp, top = 14.dp, bottom = 6.dp))
    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        ways.forEach { one ->
            val on = one.id == now
            val tint = if (on) p.onAcc else p.fg
            Row(
                Modifier
                    .heightIn(min = 40.dp)
                    .clip(RoundedCornerShape(12.dp))
                    .background(if (on) p.accFill else p.surf)
                    .selectable(selected = on, role = Role.RadioButton) { if (!on) onPick(one.id) }
                    .padding(start = 11.dp, end = 14.dp, top = 9.dp, bottom = 9.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(7.dp),
            ) {
                WayIcon(one.id, one.icon, tint, 17.dp)
                Text(one.name, color = tint, fontSize = 14.5.sp)
            }
        }
    }
}

/** 下面的按钮：摆得下的一行；次要的有两个、字放大了的，主按钮另起一行。打着字、横屏时总是一行，把地方留给表单。 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Actions(others: List<@Composable () -> Unit>, main: @Composable () -> Unit) {
    val line: @Composable (List<@Composable () -> Unit>) -> Unit = { buttons ->
        Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) { buttons.forEach { Box(Modifier.weight(1f)) { it() } } }
    }
    Column(Modifier.wide().padding(horizontal = 16.dp).padding(top = 8.dp, bottom = 16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        val fits = others.size < 2 && LocalDensity.current.fontScale <= 1.3f
        if (fits || isLandscape() || WindowInsets.isImeVisible) {
            line(others + main)
        } else {
            if (others.isNotEmpty()) line(others)
            main()
        }
    }
}
