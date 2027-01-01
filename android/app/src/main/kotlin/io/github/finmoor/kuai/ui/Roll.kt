package io.github.finmoor.kuai.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.AccessCheck
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.HostStatus
import io.github.finmoor.kuai.core.HostView
import io.github.finmoor.kuai.core.JoinCode
import io.github.finmoor.kuai.front.FormCell
import io.github.finmoor.kuai.front.RollAct
import io.github.finmoor.kuai.front.RollAsk
import io.github.finmoor.kuai.front.RollRow
import io.github.finmoor.kuai.front.RollView
import kotlin.concurrent.thread
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

// 主机名单（同电脑版 fr-ui/src/roll.rs）：哪几台可连接其他主机、答复请求、用加入码或 SSH 添加。名单在手机登录的电脑上。

/** 电脑的主机名单：变了、重新连上都重读。没读到、电脑上的 Kuai 太旧是空的。 */
@Composable
internal fun rememberRoll(core: Core?, hub: HostView?): RollView? {
    val live = hub?.status is HostStatus.Connected
    var roll by remember(core, hub?.id) { mutableStateOf<RollView?>(null) }
    val turn = if (hub != null) syncTurn(hub.id) else 0
    LaunchedEffect(core, hub?.id, live, turn) {
        if (core != null && live) call { core.roll() }.onSuccess { roll = it }
    }
    return roll
}

/** 允许、不允许一台：要先核对设备码的弹出来核对。 */
internal class Access(private val scope: CoroutineScope) {
    var check by mutableStateOf<AccessCheck?>(null)
        private set
    var busy by mutableStateOf(false)
        private set
    var error by mutableStateOf<String?>(null)
    private var again: ((String) -> AccessCheck?)? = null

    /** `act` 收核对过的设备码（头一次是空的），要核对的回那个码。 */
    fun run(code: String = "", act: (String) -> AccessCheck?) {
        if (busy) return
        busy = true
        error = null
        scope.launch {
            call { act(code) }.fold({
                check = it
                again = act
            }, { error = it.reason() })
            busy = false
        }
    }

    fun same() {
        val (code, act) = (check?.code ?: return) to (again ?: return)
        check = null
        run(code, act)
    }

    fun drop() {
        check = null
    }
}

@Composable
internal fun rememberAccess(): Access {
    val scope = rememberCoroutineScope()
    return remember { Access(scope) }
}

/** 核对设备码的弹层。 */
@Composable
internal fun AccessSheet(access: Access) {
    val check = access.check ?: return
    Sheet(access::drop, check.title, scroll = true) {
        SheetText(check.body)
        Text(check.code, color = kuai.fg, fontSize = 17.sp, lineHeight = 26.sp, fontFamily = FontFamily.Monospace, modifier = Modifier.padding(horizontal = EDGE, vertical = 6.dp))
        Btns {
            Btn(stringResource(R.string.cancel), Modifier.weight(1f), onClick = access::drop)
            Btn(check.ok, Modifier.weight(1f), Kind.MAIN, onClick = access::same)
        }
    }
}

/** 主机页上的「可连接其他主机」：拨了先问一句。不在名单里的、电脑上的 Kuai 太旧的不显示。 */
@Composable
internal fun AccessRow(core: Core, host: HostView, hub: HostView?, access: Access) {
    val live = hub?.status is HostStatus.Connected
    var row by remember(host.id) { mutableStateOf<RollRow?>(null) }
    var ask by remember(host.id) { mutableStateOf<Pair<Boolean, RollAct>?>(null) }
    val scope = rememberCoroutineScope()
    val turn = if (hub != null) syncTurn(hub.id) else 0
    LaunchedEffect(host.id, live, turn, access.busy) {
        if (live && !access.busy) call { core.rollRow(host.id) }.onSuccess { row = it }
    }
    val now = row?.takeIf { it.shown } ?: return
    SwitchRow(stringResource(R.string.host_access), now.on, sub = now.note, enabled = live && !now.fixed && !access.busy) { on ->
        // 电脑自己打开是向别的主机请求，不用再问
        if (on && host.hub) return@SwitchRow access.run { core.setAccess(host.id, true, it) }
        scope.launch {
            call { core.rollAct(if (on) "on" else "off", host.id, true) }.fold({ ask = on to it }, { access.error = it.reason() })
        }
    }
    ask?.let { (on, act) ->
        Confirm(act.title, act.body, act.ok, danger = act.danger, onDismiss = { ask = null }) {
            ask = null
            access.run { core.setAccess(host.id, on, it) }
        }
    }
}

/** 首页「待查看」里的一条请求：谁请求，拒绝、允许。 */
@Composable
internal fun AskCard(core: Core, ask: RollAsk) {
    val access = rememberAccess()
    fun answer(on: Boolean) = access.run { core.answerAccess(ask.machine, on, it) }
    Face(Modifier.padding(horizontal = 20.dp, vertical = 5.dp)) {
        Text(ask.text, color = kuai.fg, fontSize = 16.sp, lineHeight = 23.sp, fontWeight = FontWeight.Medium, modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 14.dp))
        ErrorLine(access.error)
        Row(Modifier.fillMaxWidth().padding(12.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Btn(stringResource(R.string.deny_access), Modifier.weight(1f), enabled = !access.busy) { answer(false) }
            Btn(stringResource(R.string.allow_access), Modifier.weight(1f), Kind.MAIN, busy = access.busy) { answer(true) }
        }
    }
    AccessSheet(access)
}

private fun cell(id: String, label: String, hint: String = "", kind: String = "text") = FormCell(
    id = id,
    label = label,
    kind = kind,
    required = false,
    options = emptyList(),
    text = "",
    from = null,
    stored = false,
    placeholder = hint,
    hint = "",
    advanced = false,
    source = false,
    multiline = false,
    local = false,
    host = "",
    again = false,
)

/** 添加主机：生成加入码，在新主机上输入；或者填 SSH 地址由电脑去连。`onAdded` 收新加的那台在名单里的编号。 */
@Composable
internal fun AddHostSheet(core: Core, onAdded: (String) -> Unit, onDismiss: () -> Unit) {
    var way by remember { mutableIntStateOf(0) }
    Sheet(onDismiss, stringResource(R.string.add_host)) {
        Segments(
            listOf(stringResource(R.string.join_code), stringResource(R.string.by_ssh)),
            way,
            Modifier.padding(horizontal = EDGE).padding(bottom = 14.dp).fillMaxWidth(),
        ) { way = it }
        if (way == 0) JoinPart(core) else SshPart(core, onAdded)
    }
}

/** 弹层里滚的一段：下面的按钮不跟着滚，键盘弹出时也点得到。 */
@Composable
private fun ColumnScope.Scrolled(content: @Composable ColumnScope.() -> Unit) =
    Column(Modifier.weight(1f, fill = false).fillMaxWidth().verticalScroll(rememberScrollState()), content = content)

/** 生成一个加入码，离开时作废。 */
@Composable
private fun ColumnScope.JoinPart(core: Core) {
    val p = kuai
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    var round by remember { mutableIntStateOf(0) }
    var made by remember(round) { mutableStateOf<JoinCode?>(null) }
    var error by remember(round) { mutableStateOf<String?>(null) }
    var joined by remember(round) { mutableStateOf<String?>(null) }
    var now by remember { mutableLongStateOf(System.currentTimeMillis() / 1000) }
    LaunchedEffect(round) {
        call { core.joinStart() }.fold({ made = it }, { error = it.reason() })
        while (made != null && joined == null) {
            delay(1000)
            now = System.currentTimeMillis() / 1000
            joined = made?.let { call { core.joinName(it.id) }.getOrNull() }
        }
    }
    DisposableEffect(round) {
        onDispose { made?.takeIf { joined == null }?.let { thread { core.joinCancel(it.id) } } }
    }
    val code = made
    val name = joined
    if (name != null) {
        Notice(R.drawable.ic_circle_check, stringResource(R.string.host_joined, name), tint = p.fg)
        Btns { Btn(stringResource(R.string.join_again), Modifier.weight(1f)) { round++ } }
        return
    }
    if (code == null) {
        if (error == null) Notice(0, stringResource(R.string.reading), spin = true) else ErrorLine(error)
        if (error != null) Btns { Btn(stringResource(R.string.retry), Modifier.weight(1f)) { round++ } }
        return
    }
    val left = (code.expires.toLong() - now).coerceAtLeast(0)
    Scrolled {
        Column(
            Modifier.padding(horizontal = EDGE).fillMaxWidth().clip(RoundedCornerShape(20.dp)).background(p.field).padding(vertical = 18.dp, horizontal = 12.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            SelectionContainer {
                Text(
                    code.code,
                    color = if (left > 0) p.fg else p.dim,
                    fontSize = 24.sp,
                    lineHeight = 32.sp,
                    fontWeight = FontWeight.SemiBold,
                    fontFamily = FontFamily.Monospace,
                    textAlign = TextAlign.Center,
                )
            }
            Text(
                if (left > 0) stringResource(R.string.expires_in, "%d:%02d".format(left / 60, left % 60)) else stringResource(R.string.expired),
                color = p.mute,
                fontSize = 13.5.sp,
                lineHeight = 20.sp,
                style = TextStyle(fontFeatureSettings = "tnum"),
            )
        }
        Spacer(Modifier.height(10.dp))
        Field(stringResource(R.string.host_address), code.addresses.joinToString("\n"), mono = true)
        Field(stringResource(R.string.user_name), code.user, mono = true)
        Lead(stringResource(R.string.join_hint), Modifier.padding(top = 6.dp))
    }
    var copied by remember(round) { mutableStateOf(false) }
    Btns {
        Btn(stringResource(R.string.join_renew), Modifier.weight(1f)) { round++ }
        Btn(stringResource(if (copied) R.string.join_copied else R.string.join_copy), Modifier.weight(1f), Kind.MAIN, enabled = left > 0) {
            scope.launch { clipboard.putSecret(code.text) }
            copied = true
        }
    }
}

/** 填 SSH 地址：电脑去连，要核对主机密钥的照常问。 */
@Composable
private fun ColumnScope.SshPart(core: Core, onAdded: (String) -> Unit) {
    val scope = rememberCoroutineScope()
    var typed by remember { mutableStateOf<Map<String, String>>(emptyMap()) }
    var access by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    fun of(id: String) = typed[id].orEmpty()
    Scrolled {
        Column(Modifier.padding(horizontal = EDGE)) {
            PluginForm(
                listOf(
                    cell("address", stringResource(R.string.host_address)),
                    cell("user", stringResource(R.string.user_name)),
                    cell("password", stringResource(R.string.password), stringResource(R.string.password_hint), "secret"),
                ),
                typed,
                latin = true,
            ) {
                typed = it
                error = null
            }
        }
        Spacer(Modifier.height(10.dp))
        SwitchRow(stringResource(R.string.host_access), access, sub = stringResource(if (access) R.string.access_on else R.string.access_off)) { access = it }
    }
    ErrorLine(error)
    Btns {
        Btn(stringResource(R.string.connect), Modifier.weight(1f), Kind.MAIN, enabled = of("address").isNotBlank(), busy = busy) {
            busy = true
            scope.launch {
                call { core.addListed(of("address"), of("user"), of("password"), access) }.fold(onAdded) { error = it.reason() }
                busy = false
            }
        }
    }
}
