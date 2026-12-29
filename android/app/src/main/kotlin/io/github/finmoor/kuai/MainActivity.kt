package io.github.finmoor.kuai

import android.content.Intent
import android.graphics.Color
import android.os.Build
import android.os.Bundle
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.core.graphics.drawable.toDrawable
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import io.github.finmoor.kuai.ui.App
import io.github.finmoor.kuai.ui.DarkPalette
import io.github.finmoor.kuai.ui.KuaiTheme
import io.github.finmoor.kuai.ui.LightPalette
import io.github.finmoor.kuai.ui.LockScreen
import io.github.finmoor.kuai.ui.kuai as kuaiPalette
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.launch

class MainActivity : ComponentActivity() {
    private val kuai get() = application as Kuai

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        kuai.setLang(resources.configuration.locales[0].toLanguageTag())
        // 从通知点进来的（重建窗口时不再打开一次）
        if (savedInstanceState == null) opened(intent)
        // 显示着时每秒重算一次状态（「静默 3 分钟」的时长会变）
        lifecycleScope.launch(Dispatchers.Default) {
            repeatOnLifecycle(Lifecycle.State.STARTED) {
                while (true) {
                    kuai.core?.tick()
                    delay(1000)
                }
            }
        }
        // 新版下好了：在显示着的时候拉起系统的安装程序
        lifecycleScope.launch {
            repeatOnLifecycle(Lifecycle.State.STARTED) {
                kuai.updater.confirm.collect { intent ->
                    if (intent != null) {
                        val ok = runCatching { startActivity(intent) }
                            .onFailure { android.util.Log.w(Kuai.TAG, "Could not start installer", it) }.isSuccess
                        kuai.updater.confirmShown(ok)
                    }
                }
            }
        }
        // 保持亮屏：开着设置、正看着运行中的会话时
        lifecycleScope.launch {
            combine(kuai.keepOn, kuai.watching) { on, n -> on && n > 0 }.collect { on ->
                if (on) {
                    window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
                } else {
                    window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
                }
            }
        }
        // 开着「打开时验证身份」：最近任务里不显示 Kuai 的画面（Android 13 起）
        if (Build.VERSION.SDK_INT >= 33) {
            lifecycleScope.launch { kuai.lockOn.collect { setRecentsScreenshotEnabled(!it) } }
        }
        setContent {
            val appearance by kuai.appearance.collectAsState()
            val locked by kuai.locked.collectAsState()
            val dark = when (appearance) {
                Appearance.LIGHT -> false
                Appearance.DARK -> true
                Appearance.AUTO -> isSystemInDarkTheme()
            }
            // 状态栏、导航栏的图标跟着外观（设置里选了和系统不同的也对）；系统切深浅、改字号时会按系统的重设，再设一遍
            DisposableEffect(dark, LocalConfiguration.current) {
                enableEdgeToEdge(
                    statusBarStyle = if (dark) SystemBarStyle.dark(Color.TRANSPARENT) else SystemBarStyle.light(Color.TRANSPARENT, Color.TRANSPARENT),
                    navigationBarStyle = if (dark) SystemBarStyle.dark(DARK_SCRIM) else SystemBarStyle.light(LIGHT_SCRIM, DARK_SCRIM),
                )
                // 启动时的窗口底色跟着系统的，换了外观自己换
                window.setBackgroundDrawable((if (dark) DarkPalette else LightPalette).bg.toArgb().toDrawable())
                onDispose {}
            }
            KuaiTheme(dark = dark) {
                // 横屏时挖孔、三键导航栏在侧边：内容让开（上下由各页自己让）
                Box(Modifier.fillMaxSize().background(kuaiPalette.bg).windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Horizontal))) {
                    App(kuai)
                    if (locked) LockScreen(kuai)
                }
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        opened(intent)
    }

    /** 点了待查看的通知：交给界面打开那个会话（定时任务的是那次运行）。 */
    private fun opened(intent: Intent?) {
        if (intent?.action != Notifier.ACTION_OPEN) return
        val host = intent.getStringExtra(Notifier.EXTRA_HOST) ?: return
        val session = intent.getStringExtra(Notifier.EXTRA_SESSION) ?: return
        kuai.openRequest.value = OpenRequest(
            host,
            session,
            task = intent.getStringExtra(Notifier.EXTRA_TASK).orEmpty(),
            run = intent.getStringExtra(Notifier.EXTRA_RUN).orEmpty(),
        )
    }

    override fun onStart() {
        super.onStart()
        kuai.back()
        kuai.setForeground(true)
    }

    // 回到前台查更新、接着装：系统的安装程序是对话框样式，关掉时只经过 onResume。
    // 系统的通知权限、后台运行对话框关掉时也只经过这里：重读，按设置起停前台服务
    override fun onResume() {
        super.onResume()
        kuai.updater.foreground()
        kuai.notifier.refresh()
    }

    override fun onStop() {
        super.onStop()
        if (!isChangingConfigurations) kuai.left()
        kuai.setForeground(false)
    }
}

/** 三键导航时导航栏的底色（同 enableEdgeToEdge 默认的） */
private val LIGHT_SCRIM = Color.argb(0xe6, 0xFF, 0xFF, 0xFF)
private val DARK_SCRIM = Color.argb(0x80, 0x1b, 0x1b, 0x1b)
