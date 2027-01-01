package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import io.github.finmoor.kuai.Kuai
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.McpCallback
import io.github.finmoor.kuai.core.mcpLoginView
import io.github.finmoor.kuai.core.mcpRedirect
import io.github.finmoor.kuai.core.mcpSteps
import io.github.finmoor.kuai.front.McpLogin
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** 停下收回调的以后多久（毫秒）端口才空出来 */
private const val FREED = 250L

/** 刚填的客户端同步到下一台：最多再问几次，一秒一次 */
private const val SYNCED = 8

/**
 * 登录一个服务：问主机去哪登录，浏览器跳回来的那一下在手机上收，收不到的粘贴网址。主机只认发起登录的那条连接，没成的那一次
 * 也不能再用：断开、没登录成以后重新开始。离开这一页要 [stop]。
 *
 * 登录信息只存在各台主机上：几台都要登录的（[turns]）依次来，一台成了接着问下一台。
 */
@Stable
internal class McpSignIn(val turns: List<HostDesk<McpDesk>>, private val id: String, private val name: String) {
    /** 正在登录第几台 */
    var at by mutableStateOf(0)
        private set
    val turn get() = turns[at]
    private val desk get() = turn.desk
    /** 填过客户端 */
    private var filled = false
    private var started = ""
    var view by mutableStateOf<McpLogin>(mcpLoginView(name, "{}", true))
        private set
    /** 在收浏览器跳回来的那一下 */
    var ear by mutableStateOf<McpCallback?>(null)
        private set
    /** 问到去哪登录了；没有的只能重新开始 */
    var begun by mutableStateOf(false)
        private set
    var opened by mutableStateOf(false)
    var busy by mutableStateOf(false)
        private set
    /** 这一次不能用了，要重新开始 */
    var over by mutableStateOf(false)
        private set
    var bad by mutableStateOf<String?>(null)
        private set
    var done by mutableStateOf(false)
        private set
    private var gone = false

    fun begin() = run { ask() }

    private fun run(work: suspend () -> Unit) {
        if (busy) return
        busy = true
        bad = null
        desk.scope.launch {
            work()
            busy = false
        }
    }

    /** 问正在登录的那台。[wait]：刚在上一台填的客户端还没同步过来的，最多再问几次。 */
    private suspend fun ask(wait: Int = 0) {
        val old = ear
        if (old != null) {
            hush()
            delay(FREED)
        }
        val next = call { McpCallback.open() }.getOrNull()
        call { desk.core.mcpLogin(desk.host, id, next?.redirect() ?: mcpRedirect()) }.fold({ got ->
            val shown = mcpLoginView(name, got, next != null)
            if (shown.client && filled && wait > 0 && !gone) {
                next?.stop()
                delay(1000)
                return ask(wait - 1)
            }
            started = got
            view = shown
            begun = true
            opened = false
            over = false
            // 不会跳到这里来的不占着端口
            if (gone || shown.onlyPaste || shown.client) next?.stop() else next?.let(::hear)
        }) {
            next?.stop()
            lost(it.reason())
        }
    }

    private fun hear(next: McpCallback) {
        ear = next
        desk.scope.launch {
            val url = call { next.wait() }.getOrNull()
            if (ear !== next) return@launch
            if (url != null) finish(url) else lost(desk.late)
        }
    }

    private fun hush() {
        val old = ear
        ear = null
        old?.stop()
    }

    private fun lost(why: String) {
        hush()
        over = true
        bad = why
    }

    /** 断开了：主机不再认这一次。 */
    fun cut(why: String) {
        if (!busy && !over && !view.client) lost(why)
    }

    /** 浏览器跳回来的、粘贴的网址交给主机。没成的还能再粘贴一次：粘错了的主机还等着。 */
    fun finish(url: String) = run {
        call { desk.core.mcpLoginFinish(desk.host, started, url) }.fold({
            hush()
            desk.saved(it)
            if (at + 1 == turns.size) {
                done = true
            } else {
                at++
                begun = false
                delay(FREED)
                ask(SYNCED)
            }
        }) {
            over = true
            bad = it.reason()
        }
    }

    /** 存下登记好的客户端，接着登录。 */
    fun save(client: String, secret: String) = run {
        call { desk.core.mcpLoginClient(desk.host, desk.board.orEmpty(), id, client, secret) }.fold({
            desk.saved(it)
            filled = true
            ask()
        }) { bad = it.reason() }
    }

    fun stop() {
        gone = true
        hush()
    }
}

/** 登录：写明要去的网站，点了才开浏览器；服务只认事先登记的客户端时，先填客户端。 */
@Composable
internal fun McpLoginPage(sign: McpSignIn, onClose: () -> Unit) {
    BackHandler(onBack = onClose)
    val live = sign.turn.live
    val context = LocalContext.current
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    val notifier = remember(context) { (context.applicationContext as Kuai).notifier }
    val cut = stringResource(R.string.host_not_connected)
    var back by remember { mutableStateOf("") }
    var client by remember { mutableStateOf("") }
    var secret by remember { mutableStateOf("") }
    val view = sign.view
    DisposableEffect(sign) {
        sign.begin()
        onDispose {
            sign.stop()
            notifier.hold(false)
        }
    }
    LaunchedEffect(live, sign.at) { if (!live) sign.cut(cut) }
    LaunchedEffect(sign.done) { if (sign.done) onClose() }
    LaunchedEffect(view) { back = "" }
    Page(
        head = { TopBar(view.title, onClose, close = true) },
        foot = {
            FootColumn(error = sign.bad) {
                when {
                    view.client -> Btn(stringResource(R.string.continue_label), kind = Kind.MAIN, wide = true, enabled = live && client.isNotBlank(), busy = sign.busy) { sign.save(client.trim(), secret.trim()) }
                    sign.over -> Btn(stringResource(R.string.mcp_login_again), kind = Kind.MAIN, wide = true, enabled = live, busy = sign.busy, onClick = sign::begin)
                    else -> Btn(stringResource(R.string.open_in_browser), kind = Kind.MAIN, wide = true, enabled = live && sign.begun && view.url.isNotEmpty(), busy = sign.busy) {
                        sign.opened = true
                        // 切到浏览器里的这一会儿也要连着、收得到回调
                        notifier.hold(true)
                        openUrl(context, view.url)
                    }
                }
            }
        },
    ) { pad ->
        FormBody(pad) {
            if (!sign.begun) {
                if (sign.busy) Waiting(stringResource(R.string.reading))
                return@FormBody
            }
            val opened = sign.opened && !sign.over
            val steps = mcpSteps(view.text, sign.turns.map { it.name }, sign.at.toUInt(), opened)
            Column(Modifier.outdent()) {
                Lead(steps.text)
                steps.list.forEach { one ->
                    RowItem(one.name, sub = one.text, subLead = if (one.now && opened) ({ Sticks(14.dp) }) else null, off = !one.now)
                }
            }
            if (view.client) {
                Column(Modifier.outdent()) {
                    RowItem(stringResource(R.string.mcp_callback), sub = view.redirect, subLines = 2) {
                        TextLink(stringResource(R.string.copy)) { copyText(clipboard, scope, view.redirect) }
                    }
                }
                FormField(stringResource(R.string.mcp_client_id), client, { client = it })
                FormField(stringResource(R.string.mcp_client_secret), secret, { secret = it }, secret = true)
                return@FormBody
            }
            if (opened && sign.ear != null && steps.list.isEmpty()) {
                Column(Modifier.outdent()) { Notice(0, stringResource(R.string.mcp_login_wait), spin = true) }
            }
            FormField(view.paste, back, { back = it }, hint = "http://127.0.0.1:…")
            Row(Modifier.fillMaxWidth().padding(top = 12.dp), horizontalArrangement = Arrangement.End) {
                Btn(stringResource(R.string.continue_label), enabled = live && back.isNotBlank() && !sign.busy) { sign.finish(back.trim()) }
            }
        }
    }
}
