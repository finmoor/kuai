package io.github.finmoor.kuai.ui

import android.annotation.SuppressLint
import android.content.Context
import android.text.InputType
import android.view.ContextThemeWrapper
import android.view.KeyCharacterMap
import android.view.KeyEvent
import android.view.ViewGroup
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import android.webkit.CookieManager
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.activity.OnBackPressedCallback
import androidx.activity.compose.LocalOnBackPressedDispatcherOwner
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.compose.LocalLifecycleOwner
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.WebForward
import io.github.finmoor.kuai.front.ViewWeb
import kotlinx.coroutines.delay

/**
 * 插件自己的网页：主机上的端口经链路转到手机上，在沙盒的框里打开：不能弹窗，读不到手机上的文件。深浅色照 Kuai 的
 * 外观。没有 Cookie、`localStorage`：框里的页面不算哪个网站的（没给 `allow-same-origin`：127.0.0.1 的 Cookie 不分端口，
 * 给了会碰到别的本机网页）。
 * `turn` 变了重新加载，`onUrl` 是转到手机上的地址（没有是空的）；`keys`：能弹出软键盘，把打的字当成按键交给网页。
 */
@Composable
internal fun PluginWeb(
    core: Core,
    host: String,
    view: String,
    web: ViewWeb,
    turn: Int,
    onUrl: (String) -> Unit,
    keys: WebKeys? = null,
    onRetry: () -> Unit,
) {
    val up = web.port.toInt() > 0
    var forward by remember { mutableStateOf<WebForward?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var loaded by remember { mutableStateOf(false) }
    // 换了端口（插件重新启动过）、重连以后重开的：重新转一次
    LaunchedEffect(view, web.port, web.path, turn) {
        // 旧的先停：它的页面连不上了还会报一次没加载出来
        forward = null
        error = null
        loaded = false
        if (!up) return@LaunchedEffect
        call { core.forwardPage(host, web.port, web.path) }.fold(
            {
                error = null
                forward = it
            },
            { error = it.reason() },
        )
    }
    val now = forward
    DisposableEffect(now) {
        onUrl(now?.url().orEmpty())
        onDispose {
            now?.stop()
            now?.close()
        }
    }
    val gone = stringResource(R.string.host_unreachable)
    LaunchedEffect(now) {
        while (now != null) {
            delay(2000)
            if (call { now.broken() }.getOrDefault(false)) {
                error = gone
                break
            }
        }
    }
    val why = error
    if (why != null) {
        Empty(R.drawable.ic_globe, stringResource(R.string.web_failed), why, action = stringResource(R.string.reload), onAction = onRetry)
        return
    }
    Box(Modifier.fillMaxSize().alpha(if (up) 1f else 0.5f)) {
        if (now != null) SandboxPage(now.url(), keys, onLoaded = { loaded = true }) { error = it }
        if (!loaded || !up) Box(Modifier.align(Alignment.Center)) { Spinner(22.dp) }
    }
}

/** 给网页弹出软键盘：远程桌面这类的画面不是输入框，点它不弹。 */
internal class WebKeys {
    var page: KeyPage? = null

    fun show() {
        page?.type()
    }
}

/** 能把软键盘上打的字当成按键交给网页的 WebView。按键里没有的字（如汉字）打不进去。 */
internal class KeyPage(context: Context) : WebView(context) {
    /** 软键盘是 [type] 弹出的 */
    var typing = false

    fun type() {
        typing = true
        requestFocus()
        val input = context.getSystemService(InputMethodManager::class.java)
        input.restartInput(this)
        input.showSoftInput(this, 0)
    }

    override fun onCheckIsTextEditor(): Boolean = typing || super.onCheckIsTextEditor()

    override fun onCreateInputConnection(attrs: EditorInfo): InputConnection? {
        if (!typing) return super.onCreateInputConnection(attrs)
        // 打一个字交一个，不联想
        attrs.inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        attrs.imeOptions = EditorInfo.IME_ACTION_NONE or EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_FLAG_NO_FULLSCREEN
        return object : BaseInputConnection(this, false) {
            override fun commitText(text: CharSequence, cursor: Int): Boolean {
                val map = KeyCharacterMap.load(KeyCharacterMap.VIRTUAL_KEYBOARD)
                text.forEach { char ->
                    if (char == '\n') press(KeyEvent.KEYCODE_ENTER) else map.getEvents(charArrayOf(char))?.forEach(::sendKeyEvent)
                }
                return true
            }

            override fun setComposingText(text: CharSequence, cursor: Int): Boolean = true

            override fun deleteSurroundingText(before: Int, after: Int): Boolean {
                repeat(before) { press(KeyEvent.KEYCODE_DEL) }
                repeat(after) { press(KeyEvent.KEYCODE_FORWARD_DEL) }
                return true
            }

            private fun press(code: Int) {
                sendKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, code))
                sendKeyEvent(KeyEvent(KeyEvent.ACTION_UP, code))
            }
        }
    }
}

/** 框外面的那一页：只有一个沙盒的框，底色照 Kuai 的。 */
private fun shell(url: String, dark: Boolean, back: Int): String {
    val color = "#%06x".format(back and 0xffffff)
    val scheme = if (dark) "dark" else "light"
    val src = url.replace("&", "&amp;").replace("\"", "&quot;")
    return """<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<style>html,body{margin:0;height:100%;background:$color}iframe{display:block;border:0;width:100%;height:100%;color-scheme:$scheme}</style></head>
<body><iframe sandbox="allow-scripts allow-forms" allow="clipboard-read; clipboard-write" src="$src"></iframe></body></html>"""
}

/** 网页看到的深浅色（`prefers-color-scheme`）跟着窗口的主题：Kuai 的外观可以和系统的不同，另给一个。 */
private fun themed(context: Context, dark: Boolean): Context =
    ContextThemeWrapper(context, if (dark) android.R.style.Theme_DeviceDefault_NoActionBar else android.R.style.Theme_DeviceDefault_Light_NoActionBar)

@OptIn(ExperimentalLayoutApi::class)
@SuppressLint("SetJavaScriptEnabled")
@Composable
private fun SandboxPage(url: String, keys: WebKeys?, onLoaded: () -> Unit, onError: (String) -> Unit) {
    val context = LocalContext.current
    val p = kuai
    val back = p.bg.toArgb()
    val web = remember(url, p.dark) {
        KeyPage(themed(context, p.dark)).apply {
            // 不写明的按随内容的高度算，框的 100% 成了 0
            layoutParams = ViewGroup.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT)
            settings.javaScriptEnabled = true
            settings.allowFileAccess = false
            settings.allowContentAccess = false
            settings.setGeolocationEnabled(false)
            settings.setSupportZoom(true)
            settings.builtInZoomControls = true
            settings.displayZoomControls = false
            CookieManager.getInstance().setAcceptThirdPartyCookies(this, false)
            setBackgroundColor(back)
            webViewClient = object : WebViewClient() {
                override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
                    // 框里的网址不来问，就在框里开，和浏览器里一样；来问的只有别的写法，只认他点的写信
                    if (request.hasGesture() && request.url.scheme == "mailto") openUrl(context, request.url.toString())
                    return true
                }

                override fun onPageFinished(view: WebView, at: String?) = onLoaded()

                override fun onReceivedError(view: WebView, request: WebResourceRequest, err: WebResourceError) {
                    // 只管那一页自己；它里面的一张图没读到不算
                    if (request.url.toString() == url && !err.description.contains("ERR_ABORTED")) onError(err.description.toString())
                }
            }
            loadDataWithBaseURL(null, shell(url, p.dark, back), "text/html", "utf-8", null)
        }
    }
    DisposableEffect(web) {
        keys?.page = web
        onDispose {
            if (keys?.page === web) keys.page = null
            web.stopLoading()
            web.destroy()
        }
    }
    // 框里翻页不通知：按返回时再问有没有上一页，没有的交给外面
    val owner = LocalLifecycleOwner.current
    val presses = LocalOnBackPressedDispatcherOwner.current?.onBackPressedDispatcher
    DisposableEffect(web, owner, presses) {
        val back = object : OnBackPressedCallback(true) {
            override fun handleOnBackPressed() {
                if (web.canGoBack()) return web.goBack()
                isEnabled = false
                presses?.onBackPressed()
                isEnabled = true
            }
        }
        presses?.addCallback(owner, back)
        onDispose { back.remove() }
    }
    // 软键盘收起了：之后点网页自己的输入框，照平常的打字
    val typing = WindowInsets.isImeVisible
    LaunchedEffect(web, typing) { if (!typing) web.typing = false }
    AndroidView({ web }, Modifier.fillMaxSize().clipToBounds())
}
