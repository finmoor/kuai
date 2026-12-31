package io.github.finmoor.kuai

import android.app.Application
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ApplicationInfo
import android.net.ConnectivityManager
import android.net.Network
import android.os.SystemClock
import android.util.Log
import androidx.core.content.ContextCompat
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.HostSource
import io.github.finmoor.kuai.core.HostView
import io.github.finmoor.kuai.core.FormView
import io.github.finmoor.kuai.core.JobView
import io.github.finmoor.kuai.core.Listener
import io.github.finmoor.kuai.core.NewRequest
import io.github.finmoor.kuai.core.PluginPlaces
import io.github.finmoor.kuai.core.PromptView
import io.github.finmoor.kuai.core.SendListener
import io.github.finmoor.kuai.core.SendStop
import io.github.finmoor.kuai.core.SshPage
import io.github.finmoor.kuai.front.ArchiveGroup
import io.github.finmoor.kuai.front.SessionGroup
import io.github.finmoor.kuai.front.TaskView
import io.github.finmoor.kuai.front.WaitingRow
import java.util.Locale
import java.util.TimeZone
import kotlin.concurrent.thread
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import io.github.finmoor.kuai.ui.DeskNote
import io.github.finmoor.kuai.ui.Drafts
import io.github.finmoor.kuai.ui.Follow
import io.github.finmoor.kuai.ui.Picked
import io.github.finmoor.kuai.ui.TalkBook
import io.github.finmoor.kuai.ui.Upload
import io.github.finmoor.kuai.ui.call
import io.github.finmoor.kuai.ui.reason
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** Rust 核心推来的主机和会话列表（在 Rust 的线程上写，界面收集）。 */
class Board : Listener {
    /** 核心还没给过主机列表时是空的（还在启动） */
    private val _hosts = MutableStateFlow<List<HostView>?>(null)
    private val _sources = MutableStateFlow<List<HostSource>>(emptyList())
    private val _sessions = MutableStateFlow<Map<String, List<SessionGroup>>>(emptyMap())
    private val _archives = MutableStateFlow<Map<String, List<ArchiveGroup>>>(emptyMap())
    private val _tasks = MutableStateFlow<Map<String, List<TaskView>>>(emptyMap())
    private val _ssh = MutableStateFlow<Map<String, SshPage>>(emptyMap())
    private val _prompts = MutableStateFlow<List<PromptView>>(emptyList())
    private val _waiting = MutableStateFlow<List<WaitingRow>>(emptyList())
    private val _places = MutableStateFlow<Map<String, PluginPlaces>>(emptyMap())
    private val _sync = MutableStateFlow<Map<String, Int>>(emptyMap())
    private val _jobs = MutableStateFlow<List<JobView>>(emptyList())
    private val _form = MutableStateFlow<FormView?>(null)
    val hosts: StateFlow<List<HostView>?> = _hosts

    /** 自动列出主机的各个来源，主机列表里照它分段 */
    val sources: StateFlow<List<HostSource>> = _sources
    val sessions: StateFlow<Map<String, List<SessionGroup>>> = _sessions

    /** 各主机的归档，按仓库分好组（「已归档」页） */
    val archives: StateFlow<Map<String, List<ArchiveGroup>>> = _archives
    val tasks: StateFlow<Map<String, List<TaskView>>> = _tasks
    val ssh: StateFlow<Map<String, SshPage>> = _ssh

    /** kuaid 替远程页的 ssh 问的话，先来的在前：界面一次弹一个 */
    val prompts: StateFlow<List<PromptView>> = _prompts

    /** 各台待查看的会话，新停下的在前（首页「待查看」、通知） */
    val waiting: StateFlow<List<WaitingRow>> = _waiting

    /** 各主机上的插件带来的页面、面板 */
    val places: StateFlow<Map<String, PluginPlaces>> = _places

    /** 各主机和别的主机同步的情况变过几次：开着的「同步」页照它重读 */
    val sync: StateFlow<Map<String, Int>> = _sync

    /** 插件正在做的（做得久的才有） */
    val jobs: StateFlow<List<JobView>> = _jobs

    /** 插件要人填的，一次一张 */
    val form: StateFlow<FormView?> = _form

    override fun hostsChanged(hosts: List<HostView>, sources: List<HostSource>) {
        _sources.value = sources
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

    /** 列表里主机 `host` 上会话 `id` 的标题；没有这个会话是空的。 */
    fun titleOf(host: String, id: String): String? =
        _sessions.value[host].orEmpty().firstNotNullOfOrNull { group -> group.sessions.firstOrNull { it.id == id } }?.title

    override fun prompt(prompt: PromptView) {
        _prompts.update { it + prompt }
    }

    override fun promptClosed(id: ULong) {
        _prompts.update { list -> list.filter { it.id != id } }
    }

    override fun waitingChanged(rows: List<WaitingRow>) {
        _waiting.value = rows
    }

    override fun placesChanged(host: String, places: PluginPlaces) {
        _places.update { it + (host to places) }
    }

    override fun syncChanged(host: String) {
        _sync.update { it + (host to (it[host] ?: 0) + 1) }
    }

    override fun jobsChanged(jobs: List<JobView>) {
        _jobs.value = jobs
    }

    override fun formAsked(form: FormView?) {
        _form.value = form
    }

    /** 答了（或取消了）：从列表里去掉，交回核心。 */
    fun answer(core: io.github.finmoor.kuai.core.Core, id: ULong, answer: String?) {
        _prompts.update { list -> list.filter { it.id != id } }
        core.answerPrompt(id, answer)
    }
}

/** 按了「开始」的新建会话：编号、原因都是空的是正在开，[upload]：正在传首条消息带的。开成了是会话的编号，没开成写原因。 */
internal class Start(val id: String? = null, val error: String? = null, val text: String = "", val upload: Upload? = null) {
    val busy get() = id == null && error == null

    /** 没开成的写过原因了（新建页上、提示里） */
    var told = false
}

/** 点了通知要打开的：主机上的会话，或者定时任务的一次运行（[task]、[run] 不为空时）。 */
data class OpenRequest(val host: String, val session: String, val task: String = "", val run: String = "")

class Kuai : Application() {
    val board = Board()

    /** Rust 核心：在后台线程上建（加载库要几百毫秒），建好之前是空的。 */
    @Volatile
    var core: Core? = null
        private set

    /** 现在看的主机（记在设置里，下次打开还是它）。 */
    val current = MutableStateFlow<String?>(null)

    /** 「搜索对话」里搜着的：看完一个对话回来还是原样，换了主机重新来 */
    private var talks: TalkBook? = null

    fun talks(core: Core, host: String): TalkBook = talks?.takeIf { it.host == host } ?: TalkBook(core, host).also {
        talks?.search?.close()
        talks = it
    }

    /** App 在前台。 */
    val front = MutableStateFlow(false)

    /** 正打开着的会话（主机、编号）：App 在前台时不为它发通知。 */
    val shown = MutableStateFlow<Pair<String, String>?>(null)

    /** 点了通知要打开的会话或定时任务的一次运行：界面打开后清掉。 */
    val openRequest = MutableStateFlow<OpenRequest?>(null)

    /** 顶上的提示（插件的、没发成的话），一次一条 */
    internal val note = MutableStateFlow<DeskNote?>(null)

    /** 提示上点了「打开」：界面切到那台主机以后接着办，办了清掉 */
    internal val follow = MutableStateFlow<Follow?>(null)

    private val scope = MainScope()

    /** 各主机上正在开的新会话（主机 → 那一次）：离开了新建页照样开完，界面收下结果后清掉 */
    internal val starts = MutableStateFlow<Map<String, Start>>(emptyMap())

    /** 新建页选的是「终端」的会话（`主机/编号`）：不照设置显示成对话 */
    internal val asTerm = mutableSetOf<String>()

    /** 在主机 `host` 上照 `request` 开一个会话，首条消息带上 `picked`；上一个还没开完的不再开。 */
    internal fun startSession(core: Core, host: String, request: NewRequest, picked: List<Picked>) {
        if (starts.value[host]?.busy == true) return
        val images = picked.filterIsInstance<Picked.Image>()
        val upload = Upload(0u, picked.filterIsInstance<Picked.Doc>(), if (request.chat) emptyList() else images)
        val stop = SendStop().also(upload::begun)
        starts.update { it + (host to Start(upload = upload.takeIf { it.any })) }
        val listener = object : SendListener {
            override fun progress(index: UInt, sent: ULong, total: ULong) {
                // 传完了：正在开，不能再取消
                if (!upload.progress(index.toInt(), sent.toLong(), total.toLong())) starts.update { it + (host to Start()) }
            }
        }
        scope.launch {
            val (files, broken) = withContext(Dispatchers.IO) { upload.open(this@Kuai) }
            val done = when {
                files != null -> call { core.startSession(host, request, images.map { it.input }, files, stop, listener) }
                    .onSuccess { if (!request.chat) asTerm += "$host/$it" }
                    .fold({ id -> Start(id = id, text = request.text).takeIf { id.isNotEmpty() } }, { Start(error = it.reason()) })
                broken != null -> Start(error = getString(R.string.attach_unreadable, broken))
                else -> null
            }
            // 自己取消的回到没按「开始」的样子
            starts.update { if (done == null) it - host else it + (host to done) }
        }
    }

    /** 终端字号（sp）：在终端上双指缩放调，或在设置里加减，记在设置里。 */
    var termFont = TERM_FONT
        private set

    /** 外观：跟随系统、浅色、深色（设置 → 显示），记在设置里。 */
    val appearance = MutableStateFlow(Appearance.DARK)

    /** 设置 → 显示：终端中的 AI 程序关联了对话时，打开会话先显示哪种 */
    val sessionShow = MutableStateFlow(SessionShow.CHAT)

    /** 设置 → 显示：保持亮屏（查看运行中的会话时） */
    val keepOn = MutableStateFlow(true)

    /** 正打开着的运行中的会话页（终端、对话）数：不为 0 且开着 [keepOn] 时屏幕不自动关闭 */
    val watching = MutableStateFlow(0)

    /** 设置 → 安全：打开时验证身份 */
    val lockOn = MutableStateFlow(false)

    /** 界面上的时间按哪个时区（IANA 的名字）；空的是跟随系统 */
    val zone = MutableStateFlow("")

    /** 离开多久（分钟）再回来要重新验证，0 是离开后立即 */
    val lockAfter = MutableStateFlow(LOCK_AFTER)

    /** 显示锁定画面：开着 [lockOn] 时，启动、离开超过 [lockAfter] 再回来时锁上，验证通过后解开 */
    val locked = MutableStateFlow(false)

    /** 系统的身份验证画面开着：盖住 Kuai 不算离开 */
    @Volatile
    var verifying = false

    /** 离开（窗口不可见）的时刻（[SystemClock.elapsedRealtime]），0 是没离开 */
    private var leftAt = 0L

    /** 开着通知（前台服务在跑）：切到后台也保持连接 */
    @Volatile
    private var keep = false

    @Volatile
    private var lang: String = Locale.getDefault().toLanguageTag()

    /** 检查更新、安装新版 */
    lateinit var updater: Updater
        private set

    /** 待查看的通知、后台保持连接 */
    lateinit var notifier: Notifier
        private set

    /** 各对话输入框里没发出去的 */
    internal lateinit var drafts: Drafts
        private set

    /** 默认网络换了（Wi-Fi 和移动数据之间）：让核心重新选线路。注册时立刻来的那一次不算。在后台也要收到。 */
    private val network = object : ConnectivityManager.NetworkCallback() {
        private var last: Network? = null

        override fun onAvailable(network: Network) {
            val before = last
            last = network
            if (before != null && before != network) {
                Log.i(TAG, "Default network changed from $before to $network")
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
        appearance.value = Appearance.entries.firstOrNull { it.key == ui.getString("appearance", null) } ?: Appearance.DARK
        sessionShow.value = SessionShow.entries.firstOrNull { it.key == ui.getString("session_show", null) } ?: SessionShow.CHAT
        zone.value = ui.getString("zone", null).orEmpty()
        keepOn.value = ui.getBoolean("keep_on", true)
        lockOn.value = ui.getBoolean("lock", false)
        lockAfter.value = ui.getInt("lock_after", LOCK_AFTER).takeIf { it in LOCK_AFTER_CHOICES } ?: LOCK_AFTER
        locked.value = lockOn.value
        notifier = Notifier(this)
        drafts = Drafts(this)
        getSystemService(ConnectivityManager::class.java).registerDefaultNetworkCallback(network)
        ContextCompat.registerReceiver(
            this,
            object : BroadcastReceiver() {
                override fun onReceive(context: Context, intent: Intent) = syncZone()
            },
            IntentFilter(Intent.ACTION_TIMEZONE_CHANGED),
            ContextCompat.RECEIVER_NOT_EXPORTED,
        )
        thread(name = "core-start") {
            try {
                val core = Core(filesDir.path, lang, board)
                // 调试版：添加主机做好以前，从 adb 推进外部目录的 hosts.json 和 key 导入
                val debuggable = (applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE) != 0
                val external = getExternalFilesDir(null)
                if (debuggable && external != null && core.importDebug(external.path)) {
                    Log.i(TAG, "Imported debug hosts")
                }
                try {
                    core.setSigner(StoreKey())
                } catch (e: Exception) {
                    Log.e(TAG, "Key store unavailable", e)
                }
                core.setForeground(front.value)
                core.setKeep(keep)
                core.start()
                this.core = core
                syncZone()
                // 建好之前改过的
                core.setForeground(front.value)
                core.setKeep(keep)
                core.setLang(lang)
            } catch (e: Exception) {
                Log.e(TAG, "Startup failed", e)
            }
        }
        // 开着通知：拉起前台服务（被系统结束后重开、开机后都走这里）
        notifier.sync()
    }

    fun setForeground(on: Boolean) {
        front.value = on
        if (!on) drafts.flush()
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

    /** 换了时区：记下，核心照它重新算界面上的时间。 */
    fun setZone(name: String) {
        zone.value = name
        getSharedPreferences("ui", MODE_PRIVATE).edit().putString("zone", name).apply()
        syncZone()
    }

    /** 我的时区、系统的时区告诉核心；系统换了时区也要再调。 */
    private fun syncZone() {
        val system = TimeZone.getDefault()
        core?.setZone(zone.value, system.id, system.getOffset(System.currentTimeMillis()) / 60_000)
    }

    fun setAppearance(value: Appearance) {
        appearance.value = value
        getSharedPreferences("ui", MODE_PRIVATE).edit().putString("appearance", value.key).apply()
    }

    fun setSessionShow(value: SessionShow) {
        sessionShow.value = value
        getSharedPreferences("ui", MODE_PRIVATE).edit().putString("session_show", value.key).apply()
    }

    /** 后缀 `extension` 的文件上次看的是不是预览那一面，没切过是空的。`what`：`file` 看文件，`diff` 看改动。 */
    fun side(what: String, extension: String): Boolean? {
        val ui = getSharedPreferences("ui", MODE_PRIVATE)
        val key = "side_${what}_$extension"
        return if (ui.contains(key)) ui.getBoolean(key, true) else null
    }

    fun setSide(what: String, extension: String, preview: Boolean) {
        getSharedPreferences("ui", MODE_PRIVATE).edit().putBoolean("side_${what}_$extension", preview).apply()
    }

    /** 插件库画成卡片还是列表（`StoreLayouts.now`）：没选过的是列表，手机上翻得快。 */
    var pluginLayout: String
        get() = getSharedPreferences("ui", MODE_PRIVATE).getString("plugin_layout", null) ?: "list"
        set(value) = getSharedPreferences("ui", MODE_PRIVATE).edit().putString("plugin_layout", value).apply()

    fun setKeepOn(on: Boolean) {
        keepOn.value = on
        getSharedPreferences("ui", MODE_PRIVATE).edit().putBoolean("keep_on", on).apply()
    }

    /** 运行中的会话页打开（[on]）、关上。 */
    fun watch(on: Boolean) {
        watching.update { (it + if (on) 1 else -1).coerceAtLeast(0) }
    }

    /** 开启前界面先验证一次；关上时一并解锁。 */
    fun setLock(on: Boolean) {
        lockOn.value = on
        if (!on) locked.value = false
        getSharedPreferences("ui", MODE_PRIVATE).edit().putBoolean("lock", on).apply()
    }

    fun setLockAfter(minutes: Int) {
        lockAfter.value = minutes
        getSharedPreferences("ui", MODE_PRIVATE).edit().putInt("lock_after", minutes).apply()
    }

    fun unlock() {
        locked.value = false
    }

    /** 窗口不可见了（重建窗口的不算，由界面判断）。 */
    fun left() {
        if (!verifying) leftAt = SystemClock.elapsedRealtime()
    }

    /** 窗口又可见了：离开超过 [lockAfter] 就锁上。 */
    fun back() {
        val at = leftAt
        leftAt = 0
        if (lockOn.value && at > 0 && SystemClock.elapsedRealtime() - at >= lockAfter.value * 60_000L) locked.value = true
    }

    companion object {
        const val TAG = "Kuai"

        /** 终端默认字号（sp） */
        const val TERM_FONT = 13f

        /** 终端字号能调的范围（sp）：双指缩放、设置里加减都在这里面 */
        const val TERM_FONT_MIN = 7f
        const val TERM_FONT_MAX = 24f

        /** 重新验证：默认离开 1 分钟后；能选的（分钟） */
        const val LOCK_AFTER = 1
        val LOCK_AFTER_CHOICES = listOf(0, 1, 5, 30)
    }
}

/** 外观（设置 → 显示）。`key` 是记在设置里的。 */
enum class Appearance(val key: String) { AUTO("auto"), LIGHT("light"), DARK("dark") }

/** AI 会话默认显示（设置 → 显示）。`key` 是记在设置里的。 */
enum class SessionShow(val key: String) { TERMINAL("terminal"), CHAT("chat") }
