package io.github.finmoor.kuai

import android.app.Application
import android.content.pm.ApplicationInfo
import android.net.ConnectivityManager
import android.net.Network
import android.util.Log
import io.github.finmoor.kuai.core.ArchiveGroup
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.HostView
import io.github.finmoor.kuai.core.Listener
import io.github.finmoor.kuai.core.PromptView
import io.github.finmoor.kuai.core.SessionGroup
import io.github.finmoor.kuai.core.SshPage
import io.github.finmoor.kuai.core.TaskView
import io.github.finmoor.kuai.core.WaitingRow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import java.util.Locale
import kotlin.concurrent.thread

/** Rust 核心推来的主机和会话列表（在 Rust 的线程上写，界面收集）。 */
class Board : Listener {
    /** 核心还没给过主机列表时是空的（还在启动） */
    private val _hosts = MutableStateFlow<List<HostView>?>(null)
    private val _sessions = MutableStateFlow<Map<String, List<SessionGroup>>>(emptyMap())
    private val _archives = MutableStateFlow<Map<String, List<ArchiveGroup>>>(emptyMap())
    private val _tasks = MutableStateFlow<Map<String, List<TaskView>>>(emptyMap())
    private val _ssh = MutableStateFlow<Map<String, SshPage>>(emptyMap())
    private val _prompts = MutableStateFlow<List<PromptView>>(emptyList())
    private val _waiting = MutableStateFlow<List<WaitingRow>>(emptyList())
    val hosts: StateFlow<List<HostView>?> = _hosts
    val sessions: StateFlow<Map<String, List<SessionGroup>>> = _sessions

    /** 各主机的归档，按仓库分好组（「已归档」页） */
    val archives: StateFlow<Map<String, List<ArchiveGroup>>> = _archives
    val tasks: StateFlow<Map<String, List<TaskView>>> = _tasks
    val ssh: StateFlow<Map<String, SshPage>> = _ssh

    /** kuaid 替 SSH 页的 ssh 问的话，先来的在前：界面一次弹一个 */
    val prompts: StateFlow<List<PromptView>> = _prompts

    /** 各台待查看的会话，新停下的在前（首页「待查看」、通知） */
    val waiting: StateFlow<List<WaitingRow>> = _waiting

    override fun hostsChanged(hosts: List<HostView>) {
        _hosts.value = hosts
    }

    override fun sessionsChanged(host: String, groups: List<SessionGroup>) {
        _sessions.update { it + (host to groups) }
    }

    override fun archivesChanged(host: String, groups: List<ArchiveGroup>) {
        _archives.update { it + (host to groups) }
    }

    override fun tasksChanged(host: String, tasks: List<TaskView>) {
        _tasks.update { it + (host to tasks) }
    }

    override fun sshChanged(host: String, page: SshPage) {
        _ssh.update { it + (host to page) }
    }

    override fun prompt(prompt: PromptView) {
        _prompts.update { it + prompt }
    }

    override fun promptClosed(id: ULong) {
        _prompts.update { list -> list.filter { it.id != id } }
    }

    override fun waitingChanged(rows: List<WaitingRow>) {
        _waiting.value = rows
    }

    /** 答了（或取消了）：从列表里去掉，交回核心。 */
    fun answer(core: io.github.finmoor.kuai.core.Core, id: ULong, answer: String?) {
        _prompts.update { list -> list.filter { it.id != id } }
        core.answerPrompt(id, answer)
    }
}

class Kuai : Application() {
    val board = Board()

    /** Rust 核心：在后台线程上建（加载库要几百毫秒），建好之前是空的。 */
    @Volatile
    var core: Core? = null
        private set

    /** 现在看的主机（记在设置里，下次打开还是它）。 */
    val current = MutableStateFlow<String?>(null)

    /** 屏幕上正打开着的会话（主机、编号）：App 在前台时不为它发通知。 */
    val shown = MutableStateFlow<Pair<String, String>?>(null)

    /** 点了通知要打开的会话（主机、编号）：界面打开后清掉。 */
    val openRequest = MutableStateFlow<Pair<String, String>?>(null)

    /** 终端字号（sp）：在终端上双指缩放调，或在设置里加减，记在设置里。 */
    var termFont = TERM_FONT
        private set

    /** 外观：跟随系统、浅色、深色（设置 → 显示），记在设置里。 */
    val appearance = MutableStateFlow(Appearance.AUTO)

    @Volatile
    private var foreground = false

    /** 开着通知（前台服务在跑）：切到后台也保持连接 */
    @Volatile
    private var keep = false

    @Volatile
    private var lang: String = Locale.getDefault().language

    /** 检查更新、安装新版 */
    lateinit var updater: Updater
        private set

    /** 待查看的通知、后台保持连接 */
    lateinit var notifier: Notifier
        private set

    /** 默认网络换了（Wi-Fi 和移动数据之间）：让核心重新选线路。注册时立刻来的那一次不算。在后台也要收到。 */
    private val network = object : ConnectivityManager.NetworkCallback() {
        private var last: Network? = null

        override fun onAvailable(network: Network) {
            val before = last
            last = network
            if (before != null && before != network) {
                Log.i(TAG, "默认网络换了：$before -> $network")
                core?.networkChanged()
            }
        }
    }

    override fun onCreate() {
        super.onCreate()
        updater = Updater(this)
        val ui = getSharedPreferences("ui", MODE_PRIVATE)
        current.value = ui.getString("host", null)
        termFont = ui.getFloat("term_font", TERM_FONT)
        appearance.value = Appearance.entries.firstOrNull { it.key == ui.getString("appearance", null) } ?: Appearance.AUTO
        notifier = Notifier(this)
        getSystemService(ConnectivityManager::class.java).registerDefaultNetworkCallback(network)
        thread(name = "core-start") {
            try {
                val core = Core(filesDir.path, lang, board)
                // 调试版：添加主机做好以前，从 adb 推进外部目录的 hosts.json 和 key 导入
                val debuggable = (applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE) != 0
                val external = getExternalFilesDir(null)
                if (debuggable && external != null && core.importDebug(external.path)) {
                    Log.i(TAG, "已导入调试用的主机")
                }
                try {
                    core.setSigner(StoreKey())
                } catch (e: Exception) {
                    Log.e(TAG, "密钥库不可用", e)
                }
                core.setForeground(foreground)
                core.setKeep(keep)
                core.start()
                this.core = core
                // 建好之前改过的
                core.setForeground(foreground)
                core.setKeep(keep)
                core.setLang(lang)
            } catch (e: Exception) {
                Log.e(TAG, "启动失败", e)
            }
        }
        // 开着通知：拉起前台服务（被系统结束后重开、开机后都走这里）
        notifier.sync()
    }

    fun setForeground(on: Boolean) {
        foreground = on
        core?.setForeground(on)
    }

    /** 前台服务起来、停下时调。 */
    fun setKeep(on: Boolean) {
        keep = on
        core?.setKeep(on)
    }

    /** 界面语言（系统或本应用的语言设置换了窗口会重建，那时调）。 */
    fun setLang(lang: String) {
        this.lang = lang
        core?.setLang(lang)
    }

    fun select(host: String) {
        current.value = host
        getSharedPreferences("ui", MODE_PRIVATE).edit().putString("host", host).apply()
    }

    fun setTermFont(sp: Float) {
        termFont = sp
        getSharedPreferences("ui", MODE_PRIVATE).edit().putFloat("term_font", sp).apply()
    }

    fun setAppearance(value: Appearance) {
        appearance.value = value
        getSharedPreferences("ui", MODE_PRIVATE).edit().putString("appearance", value.key).apply()
    }

    companion object {
        const val TAG = "Kuai"

        /** 终端默认字号（sp） */
        const val TERM_FONT = 13f

        /** 终端字号能调的范围（sp）：双指缩放、设置里加减都在这里面 */
        const val TERM_FONT_MIN = 7f
        const val TERM_FONT_MAX = 24f
    }
}

/** 外观（设置 → 显示）。`key` 是记在设置里的。 */
enum class Appearance(val key: String) { AUTO("auto"), LIGHT("light"), DARK("dark") }
