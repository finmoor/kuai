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
import io.github.finmoor.kuai.front.McpLogin
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** 停下收回调的以后多久（毫秒）端口才空出来 */
private const val FREED = 250L

/**
 * 登录一个服务：问主机去哪登录，浏览器跳回来的那一下在手机上收，收不到的粘贴网址。主机只认发起登录的那条连接，没成的那一次
 * 也不能再用：断开、没登录成以后重新开始。离开这一页要 [stop]。
 */
@Stable
internal class McpSignIn(private val desk: McpDesk, private val id: String, private val name: String) {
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

    private suspend fun ask() {
        val old = ear
        if (old != null) {
            hush()
            delay(FREED)
        }
        val next = call { McpCallback.open() }.getOrNull()
        call { desk.core.mcpLogin(desk.host, id, next?.redirect() ?: mcpRedirect()) }.fold({ got ->
            val shown = mcpLoginView(name, got, next != null)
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
            done = true
        }) {
            over = true
            bad = it.reason()
        }
    }

    /** 存下登记好的客户端，接着登录。 */
    fun save(client: String, secret: String) = run {
        call { desk.core.mcpLoginClient(desk.host, desk.board.orEmpty(), id, client, secret) }.fold({
            desk.saved(it)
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
internal fun McpLoginPage(sign: McpSignIn, live: Boolean, onClose: () -> Unit) {
    BackHandler(onBack = onClose)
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
    LaunchedEffect(live) { if (!live) sign.cut(cut) }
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
            Column(Modifier.outdent()) { Lead(view.text) }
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
            if (sign.opened && sign.ear != null && !sign.over) {
                Column(Modifier.outdent()) { Notice(0, stringResource(R.string.mcp_login_wait), spin = true) }
            }
            FormField(view.paste, back, { back = it }, hint = "http://127.0.0.1:…")
            Row(Modifier.fillMaxWidth().padding(top = 12.dp), horizontalArrangement = Arrangement.End) {
                Btn(stringResource(R.string.continue_label), enabled = live && back.isNotBlank() && !sign.busy) { sign.finish(back.trim()) }
            }
        }
    }
}
