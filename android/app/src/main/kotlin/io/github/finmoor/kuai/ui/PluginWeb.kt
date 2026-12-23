package io.github.finmoor.kuai.ui

import android.annotation.SuppressLint
import android.content.Context
import android.net.Uri
import android.view.ContextThemeWrapper
import android.webkit.CookieManager
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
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
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.WebForward
import io.github.finmoor.kuai.front.ViewWeb
import kotlinx.coroutines.delay

/**
 * 插件自己的网页：主机上的端口经链路转到手机上，在沙盒的框里打开：不能弹窗，读不到手机上的文件。深浅色照 Kuai 的
 * 外观。没有 Cookie、`localStorage`：框外面那页不是网站，框里的算第三方的，第三方的 Cookie 不收；网页存储默认关着。
 * `turn` 变了重新加载，`onUrl` 是转到手机上的地址（没有是空的）。
 */
@Composable
internal fun PluginWeb(core: Core, host: String, view: String, web: ViewWeb, turn: Int, onUrl: (String) -> Unit, onRetry: () -> Unit) {
    val up = web.port.toInt() > 0
    var forward by remember { mutableStateOf<WebForward?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var loaded by remember { mutableStateOf(false) }
    // 换了端口（插件重新启动过）、重连以后重开的：重新转一次
    LaunchedEffect(view, web.port, web.path, turn) {
        error = null
        loaded = false
        if (!up) return@LaunchedEffect
        call { core.forwardUrl(host, "http://127.0.0.1:${web.port}${web.path}") }.fold({ forward = it }, { error = it.reason() })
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
        if (now != null) SandboxPage(now.url(), onLoaded = { loaded = true }) { error = it }
        if (!loaded || !up) Box(Modifier.align(Alignment.Center)) { Spinner(22.dp) }
    }
}

/** 框外面的那一页：只有一个沙盒的框，底色照 Kuai 的。 */
private fun shell(url: String, dark: Boolean, back: Int): String {
    val color = "#%06x".format(back and 0xffffff)
    val scheme = if (dark) "dark" else "light"
    val src = url.replace("&", "&amp;").replace("\"", "&quot;")
    return """<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<style>html,body{margin:0;height:100%;background:$color}iframe{display:block;border:0;width:100%;height:100%;color-scheme:$scheme}</style></head>
<body><iframe sandbox="allow-scripts allow-forms allow-same-origin" allow="clipboard-read; clipboard-write" src="$src"></iframe></body></html>"""
}

/** 网页看到的深浅色（`prefers-color-scheme`）跟着窗口的主题：Kuai 的外观可以和系统的不同，另给一个。 */
private fun themed(context: Context, dark: Boolean): Context =
    ContextThemeWrapper(context, if (dark) android.R.style.Theme_DeviceDefault_NoActionBar else android.R.style.Theme_DeviceDefault_Light_NoActionBar)

@SuppressLint("SetJavaScriptEnabled")
@Composable
private fun SandboxPage(url: String, onLoaded: () -> Unit, onError: (String) -> Unit) {
    val context = LocalContext.current
    val p = kuai
    val back = p.bg.toArgb()
    var canBack by remember(url) { mutableStateOf(false) }
    val web = remember(url, p.dark) {
        WebView(themed(context, p.dark)).apply {
            settings.javaScriptEnabled = true
            settings.allowFileAccess = false
            settings.allowContentAccess = false
            settings.setGeolocationEnabled(false)
            settings.setSupportZoom(true)
            settings.builtInZoomControls = true
            settings.displayZoomControls = false
            CookieManager.getInstance().setAcceptThirdPartyCookies(this, false)
            setBackgroundColor(back)
            val own = Uri.parse(url)
            webViewClient = object : WebViewClient() {
                override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
                    val target = request.url
                    if (target.host == own.host && target.port == own.port) return false
                    // 别的网站交给浏览器；不是他点的不跳
                    if (request.hasGesture() && target.scheme in listOf("http", "https", "mailto")) openUrl(context, target.toString())
                    return true
                }

                override fun doUpdateVisitedHistory(view: WebView, at: String?, isReload: Boolean) {
                    canBack = view.canGoBack()
                }

                override fun onPageFinished(view: WebView, at: String?) {
                    canBack = view.canGoBack()
                    onLoaded()
                }

                override fun onReceivedError(view: WebView, request: WebResourceRequest, err: WebResourceError) {
                    // 只管那一页自己；它里面的一张图没读到不算
                    if (request.url.toString() == url && !err.description.contains("ERR_ABORTED")) onError(err.description.toString())
                }
            }
            loadDataWithBaseURL(null, shell(url, p.dark, back), "text/html", "utf-8", null)
        }
    }
    DisposableEffect(web) {
        onDispose {
            web.stopLoading()
            web.destroy()
        }
    }
    BackHandler(enabled = canBack) { web.goBack() }
    AndroidView({ web }, Modifier.fillMaxSize().clipToBounds())
}
