package io.github.finmoor.kuai

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.net.Uri
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import android.provider.Settings
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import io.github.finmoor.kuai.core.HostStatus
import io.github.finmoor.kuai.core.HostView
import io.github.finmoor.kuai.front.AskViewKind
import io.github.finmoor.kuai.front.WaitWhy
import io.github.finmoor.kuai.front.WaitingRow
import io.github.finmoor.kuai.ui.reason
import kotlin.concurrent.thread
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.launch

/** 待查看时通知到什么程度（设置 → 通知）。 */
enum class NotifyLevel(val key: String) {
    /** 等待确认、等待回答、出错、有新回复（含终端静默） */
    ALL("all"),

    /** 等待确认、等待回答 */
    ASK("ask"),

    /** 不通知，也不在后台保持连接 */
    OFF("off"),
}

/** App 外的几处设置：系统允不允许发通知、受不受电池优化限制。 */
object SystemSide {
    fun notificationsAllowed(context: Context): Boolean {
        val granted = Build.VERSION.SDK_INT < 33 ||
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED
        return granted && NotificationManagerCompat.from(context).areNotificationsEnabled()
    }

    fun unrestricted(context: Context): Boolean =
        context.getSystemService(PowerManager::class.java).isIgnoringBatteryOptimizations(context.packageName)

    /** 系统的「允许始终在后台运行」对话框。 */
    fun askUnrestricted(context: Context) {
        val intent = Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, Uri.parse("package:" + context.packageName))
        try {
            context.startActivity(intent)
        } catch (e: Exception) {
            Log.w(Kuai.TAG, "Could not open background activity settings", e)
            try {
                context.startActivity(Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS))
            } catch (e: Exception) {
                Log.w(Kuai.TAG, "Could not open battery optimization settings", e)
            }
        }
    }

    /** 系统设置里这个 App 的通知页（系统禁止了通知时）。 */
    fun openNotificationSettings(context: Context) {
        val intent = Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName)
        runCatching { context.startActivity(intent) }.onFailure { Log.w(Kuai.TAG, "Could not open notification settings", it) }
    }

    /** 系统设置里这个 App 的语言（Android 13 起）。 */
    fun openLanguageSettings(context: Context) {
        val intent = Intent(Settings.ACTION_APP_LOCALE_SETTINGS, Uri.fromParts("package", context.packageName, null))
        runCatching { context.startActivity(intent) }.onFailure { Log.w(Kuai.TAG, "Could not open language settings", it) }
    }
}

/**
 * 待查看的通知：按核心推来的各台待查看（[io.github.finmoor.kuai.Board.waiting]）发、收回；开着通知时让前台服务
 * （[KeepService]）在后台保持连接。
 *
 * 只为新出现的待查看发：每一次停下记一个印记（主机、会话、核心给的这一次的记号），见过的不再发，
 * 印记存在设置里，App 被系统结束后重开也不重发。手机上正看着的会话不发；锁屏、切出去时还在等人处理的补发。
 */
class Notifier(private val app: Kuai) {
    private val prefs = app.getSharedPreferences("notify", Context.MODE_PRIVATE)
    private val manager = NotificationManagerCompat.from(app)

    private val _level = MutableStateFlow(load())
    private val _decided = MutableStateFlow(prefs.getBoolean("decided", false))
    private val _allowed = MutableStateFlow(SystemSide.notificationsAllowed(app))
    private val _unrestricted = MutableStateFlow(SystemSide.unrestricted(app))

    /** 通知范围 */
    val level: StateFlow<NotifyLevel> = _level

    /** 首页「开启通知」答过了（开或不开） */
    val decided: StateFlow<Boolean> = _decided

    /** 系统允许发通知 */
    val allowed: StateFlow<Boolean> = _allowed

    /** 不受电池优化限制（允许始终在后台运行） */
    val unrestricted: StateFlow<Boolean> = _unrestricted

    /** 请求过通知权限：被拒过的系统不一定再弹框，设置里点了改去系统设置 */
    var askedPermission: Boolean
        get() = prefs.getBoolean("asked", false)
        set(value) = prefs.edit().putBoolean("asked", value).apply()

    /** 见过的印记，先见的在前 */
    private val seen = LinkedHashSet(prefs.getString("marks", "").orEmpty().lines().filter { it.isNotEmpty() })

    /** 正看着时来的、要人处理的，没发通知：切出去时还在等就补发 */
    private val held = mutableSetOf<String>()

    /** 还在等的各是什么时候开始等的（毫秒）：再发一次时时间不跟着动。主机给的照「多久以前」倒推，每次差一点，边干边问的
     * 还一直是现在 */
    private val times = HashMap<String, Long>()

    /** 发着的待查看通知：标签 → 印记 */
    private val posted = mutableMapOf<String, String>()

    /** 这一次运行里连上过的主机：它们的待查看是新的，没了才收回通知（刚启动还没连上时列表是空的） */
    private val reported = mutableSetOf<String>()

    @OptIn(ExperimentalCoroutinesApi::class)
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default.limitedParallelism(1))

    init {
        channels()
        // 上一次运行发着、还没划掉的
        try {
            app.getSystemService(NotificationManager::class.java).activeNotifications
                .filter { it.id == WAIT_ID && it.tag != null }
                .forEach { posted[it.tag] = "" }
        } catch (e: Exception) {
            Log.w(Kuai.TAG, "Could not read active notifications", e)
        }
        scope.launch {
            combine(app.board.waiting, app.board.hosts, _level, _decided, _allowed) { rows, hosts, _, _, _ -> rows to hosts }
                .combine(combine(app.shown, app.front, ::Pair)) { (rows, hosts), at -> Triple(rows, hosts, at) }
                .collect { (rows, hosts, at) -> update(rows, hosts.orEmpty(), at.first, at.second) }
        }
    }

    /** 默认关 */
    private fun load(): NotifyLevel {
        val key = prefs.getString("level", NotifyLevel.OFF.key)
        return NotifyLevel.entries.firstOrNull { it.key == key } ?: NotifyLevel.OFF
    }

    /** 首页的卡片：开（存过范围的照存的，不然全部）或不开（关闭）。 */
    fun decide(on: Boolean) {
        if (!on) _level.value = NotifyLevel.OFF
        else if (_level.value == NotifyLevel.OFF) _level.value = NotifyLevel.ALL
        _decided.value = true
        prefs.edit().putBoolean("decided", true).putString("level", _level.value.key).apply()
        refresh()
    }

    fun setLevel(level: NotifyLevel) {
        _level.value = level
        _decided.value = true
        prefs.edit().putBoolean("decided", true).putString("level", level.key).apply()
        sync()
    }

    /** 回到前台、系统对话框关掉后：重读系统的两项，按设置起停前台服务。渠道名跟着换了的语言重写。 */
    fun refresh() {
        channels()
        _allowed.value = SystemSide.notificationsAllowed(app)
        _unrestricted.value = SystemSide.unrestricted(app)
        sync()
    }

    /** 开着通知 */
    val keeping: Boolean
        get() = _decided.value && _level.value != NotifyLevel.OFF && _allowed.value

    /** 正在浏览器里登录：没开通知也不能断开（[hold]） */
    private var holding = false

    /** 开着通知，或者正在浏览器里登录：要在后台保持连接 */
    val serving: Boolean
        get() = keeping || holding

    /** 去浏览器里登录的这一会儿（[on]）在后台也保持连接。 */
    fun hold(on: Boolean) {
        holding = on
        sync()
    }

    /** 按设置起停前台服务。起不来（系统不让在后台起）的等下次回到前台。 */
    fun sync() {
        val intent = Intent(app, KeepService::class.java)
        if (serving) {
            runCatching { ContextCompat.startForegroundService(app, intent) }
                .onFailure { Log.w(Kuai.TAG, "Could not start foreground service", it) }
        } else {
            app.stopService(intent)
        }
    }

    private fun wanted(row: WaitingRow): Boolean = when (_level.value) {
        NotifyLevel.ALL -> true
        NotifyLevel.ASK -> row.why == WaitWhy.ASK || row.why == WaitWhy.QUESTION
        NotifyLevel.OFF -> false
    }

    /** [shown]：打开着的会话；[front]：App 在前台（不在前台的，打开着也没在看）。 */
    private fun update(rows: List<WaitingRow>, hosts: List<HostView>, shown: Pair<String, String>?, front: Boolean) {
        hosts.filter { it.status is HostStatus.Connected }.forEach { reported += it.id }
        val active = keeping
        val now = rows.associateBy { tagOf(it.host, it.session) }
        val marks = rows.mapTo(mutableSetOf(), ::stampOf)
        val open = { row: WaitingRow -> front && shown == (row.host to row.session) }
        held.retainAll(marks)
        times.keys.retainAll(marks)
        rows.forEach { row -> times.getOrPut(stampOf(row)) { row.since.toLong() * 1000 } }
        var changed = false
        for (row in rows) {
            val stamp = stampOf(row)
            val fresh = seen.add(stamp)
            changed = changed || fresh
            if (fresh && open(row) && row.needs) held += stamp
            val late = !front && held.remove(stamp)
            if ((fresh || late) && active && wanted(row) && !open(row)) post(row, stamp)
        }
        for ((tag, _) in posted.toList()) {
            val row = now[tag]
            val gone = when {
                !active -> true
                row == null -> tag.substringBefore('/') in reported
                else -> !wanted(row) || open(row)
            }
            if (gone) cancelNow(tag)
        }
        if (!changed) return
        // 只留最近的，免得越存越多；还在等的不去掉
        val old = seen.filter { it !in marks }
        seen -= old.take((seen.size - SEEN_MAX).coerceAtLeast(0)).toSet()
        prefs.edit().remove("seen").putString("marks", seen.joinToString("\n")).apply()
    }

    private fun post(row: WaitingRow, stamp: String) {
        if (ContextCompat.checkSelfPermission(app, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED &&
            Build.VERSION.SDK_INT >= 33
        ) {
            return
        }
        val tag = tagOf(row.host, row.session)
        manager.notify(tag, WAIT_ID, build(row, tag))
        posted[tag] = stamp
    }

    private fun cancelNow(tag: String) {
        manager.cancel(tag, WAIT_ID)
        posted.remove(tag)
    }

    /** 回答了 [ask]：收回这一条（会话不再待查看时也会收回，这里先收）。已经换成下一件的不动。 */
    fun cancel(tag: String, ask: String) {
        scope.launch { if (posted[tag].orEmpty().let { it.isEmpty() || it.endsWith(":ask:$ask") }) cancelNow(tag) }
    }

    /** 点了「允许」「拒绝」：[ask] 那一条换成「正在回答」，不留能再点的按钮。 */
    fun answering(host: String, session: String, ask: String) = again(host, session, ask, app.getString(R.string.answering), false)

    /** 在通知上回答失败：照原样再发一次，写上原因，按钮留着。 */
    fun answerFailed(host: String, session: String, ask: String, reason: String) =
        again(host, session, ask, app.getString(R.string.answer_failed, reason), true)

    private fun again(host: String, session: String, ask: String, note: String, buttons: Boolean) {
        scope.launch {
            val row = app.board.waiting.value.firstOrNull { it.host == host && it.session == session } ?: return@launch
            val tag = tagOf(host, session)
            if (row.ask?.id != ask) return@launch
            if (ContextCompat.checkSelfPermission(app, Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED ||
                Build.VERSION.SDK_INT < 33
            ) {
                manager.notify(tag, WAIT_ID, build(row, tag, note, buttons))
                posted[tag] = stampOf(row)
            }
        }
    }

    /** [note]：正文换成这一句（在通知上回答时），不再响；[buttons]：给不给「允许」「拒绝」。 */
    private fun build(row: WaitingRow, tag: String, note: String? = null, buttons: Boolean = true): Notification {
        // 定时任务启动失败也要人处理
        val need = row.why == WaitWhy.ASK || row.why == WaitWhy.QUESTION || (row.run.isNotEmpty() && row.why == WaitWhy.FAILED)
        val approve = row.ask?.kind as? AskViewKind.Approve
        val what = approve?.what.orEmpty()
        val first = what.lineSequence().firstOrNull().orEmpty()
        // 一句里已写了命令的头一行（「等待确认 · 运行 npm test」）；没写的（网址这些）接在后面；有新回复的写 AI 最后
        // 一段回复；别的写原因和回复（同电脑版）
        val text = when {
            note != null -> note
            first.isNotEmpty() && !row.text.contains(first) -> row.text + " · " + first
            what.isNotEmpty() -> row.text
            !row.needs && row.run.isEmpty() && row.preview.isNotEmpty() -> row.preview
            row.preview.isNotEmpty() && row.why != WaitWhy.ASK -> row.text + " · " + row.preview
            else -> row.text
        }
        // 展开时多行的命令整段放第二行
        val big = if (note == null && what.isNotEmpty() && !text.contains(what)) row.text.substringBefore(" · ") + "\n" + what else text
        val builder = NotificationCompat.Builder(app, if (need) CH_NEED else CH_OTHER)
            .setSmallIcon(R.drawable.ic_kuai)
            .setContentTitle(row.title)
            .setContentText(text)
            .setStyle(NotificationCompat.BigTextStyle().bigText(big))
            .setSubText(row.hostName)
            .setWhen(times[stampOf(row)] ?: (row.since.toLong() * 1000))
            .setShowWhen(true)
            // 要人处理的每次都响；本轮结束这些在通知栏里还有这个会话的就不再响（脚本、别的 AI 连着发时一轮一响）
            .setOnlyAlertOnce(note != null || !need)
            .setAutoCancel(true)
            .setCategory(if (need) NotificationCompat.CATEGORY_REMINDER else NotificationCompat.CATEGORY_STATUS)
            .setPriority(if (need) NotificationCompat.PRIORITY_HIGH else NotificationCompat.PRIORITY_DEFAULT)
            .setContentIntent(openIntent(app, row.host, row.session, row.task, row.run))
        // 允许、拒绝直接在通知上：批准工具调用、批准计划（让人选的卡片、提问要打开会话）
        val ask = row.ask
        val choices = when (val kind = ask?.kind) {
            is AskViewKind.Approve -> if (kind.custom) null else kind.allow?.let { a -> kind.deny?.let { d -> a to d } }
            is AskViewKind.Plan -> kind.allow?.let { a -> kind.deny?.let { d -> a to d } }
            else -> null
        }
        if (ask != null && choices != null && buttons) {
            val (allow, deny) = choices
            val allowAction = NotificationCompat.Action.Builder(0, allow.label, answerIntent(row, tag, ask.id, allow.id))
                // 允许要先解锁：锁屏上别人拿着手机不能替你批准
                .setAuthenticationRequired(true)
                .build()
            val denyAction = NotificationCompat.Action.Builder(0, deny.label, answerIntent(row, tag, ask.id, deny.id)).build()
            builder.addAction(allowAction).addAction(denyAction)
        }
        return builder.build()
    }

    /**
     * 一个按钮只对应一件确认的一个选项，点一次作废：系统照 `data` 分是不是同一个，来了下一件不会改到这一件的按钮上
     * （点「允许」要先解锁，这几秒里可能已经换了一件）。
     */
    private fun answerIntent(row: WaitingRow, tag: String, ask: String, choice: String): PendingIntent {
        val intent = Intent(app, AnswerReceiver::class.java)
            .setData(Uri.Builder().scheme("kuai").authority("answer").appendPath(row.host).appendPath(row.session).appendPath(ask).appendPath(choice).build())
            .putExtra(EXTRA_HOST, row.host)
            .putExtra(EXTRA_SESSION, row.session)
            .putExtra(EXTRA_ASK, ask)
            .putExtra(EXTRA_CHOICE, choice)
            .putExtra(EXTRA_TAG, tag)
        return PendingIntent.getBroadcast(
            app,
            0,
            intent,
            PendingIntent.FLAG_ONE_SHOT or PendingIntent.FLAG_IMMUTABLE,
        )
    }

    private fun channels() {
        val manager = app.getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(
            NotificationChannel(CH_NEED, app.getString(R.string.channel_need), NotificationManager.IMPORTANCE_HIGH),
        )
        manager.createNotificationChannel(
            NotificationChannel(CH_OTHER, app.getString(R.string.channel_other), NotificationManager.IMPORTANCE_DEFAULT),
        )
        manager.createNotificationChannel(
            NotificationChannel(CH_KEEP, app.getString(R.string.channel_keep), NotificationManager.IMPORTANCE_MIN).apply {
                setShowBadge(false)
            },
        )
    }

    companion object {
        const val CH_NEED = "need"
        const val CH_OTHER = "other"
        const val CH_KEEP = "keep"
        const val WAIT_ID = 1
        const val KEEP_ID = 2
        const val EXTRA_HOST = "host"
        const val EXTRA_SESSION = "session"
        const val EXTRA_TASK = "task"
        const val EXTRA_RUN = "run"
        const val EXTRA_ASK = "ask"
        const val EXTRA_CHOICE = "choice"
        const val EXTRA_TAG = "tag"
        const val ACTION_OPEN = "io.github.finmoor.kuai.OPEN"
        private const val SEEN_MAX = 300

        fun tagOf(host: String, session: String) = "$host/$session"

        private fun stampOf(row: WaitingRow) = "${row.host}/${row.session}:${row.mark}"

        /** 点通知：打开 App，切到那台主机、打开会话（定时任务的打开那次运行）。 */
        fun openIntent(context: Context, host: String?, session: String?, task: String = "", run: String = ""): PendingIntent {
            val intent = Intent(context, MainActivity::class.java)
                .setAction(ACTION_OPEN)
                // 上面还压着系统的对话框、相册、相机时收掉它们，回到原来的窗口；不然会另开一个
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP)
            if (host != null && session != null) intent.putExtra(EXTRA_HOST, host).putExtra(EXTRA_SESSION, session)
            if (run.isNotEmpty()) intent.putExtra(EXTRA_TASK, task).putExtra(EXTRA_RUN, run)
            return PendingIntent.getActivity(
                context,
                if (host != null && session != null) tagOf(host, session).hashCode() else 0,
                intent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )
        }
    }
}

/** 开着通知、去浏览器里登录时在后台保持与电脑的连接：一条静默的常驻通知，写连着哪台。 */
class KeepService : Service() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
    private var watch: Job? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        val kuai = application as Kuai
        start(kuai.board.hosts.value.orEmpty())
        kuai.setKeep(true)
        watch = scope.launch { kuai.board.hosts.collect { start(it.orEmpty()) } }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val kuai = application as Kuai
        // 关了通知以后系统又把它拉起来（START_STICKY）：不用了就停
        if (!kuai.notifier.serving) stopSelf()
        return START_STICKY
    }

    private fun start(hosts: List<HostView>) {
        val hub = hosts.firstOrNull { it.hub }
        val text = when {
            hub == null -> getString(R.string.app_name)
            hub.status is HostStatus.Connected -> getString(R.string.keep_connected, hub.name)
            hub.status is HostStatus.Connecting -> getString(R.string.connecting_to, hub.name)
            else -> getString(R.string.unreachable_title, hub.name)
        }
        val notification = NotificationCompat.Builder(this, Notifier.CH_KEEP)
            .setSmallIcon(R.drawable.ic_kuai)
            .setContentTitle(text)
            .setOngoing(true)
            .setShowWhen(false)
            .setSilent(true)
            .setPriority(NotificationCompat.PRIORITY_MIN)
            .setCategory(NotificationCompat.CATEGORY_SERVICE)
            .setContentIntent(Notifier.openIntent(this, null, null))
            .build()
        val type = if (Build.VERSION.SDK_INT >= 34) ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE else 0
        // 系统不让进前台：停掉，免得超时被系统当成崩溃
        runCatching { ServiceCompat.startForeground(this, Notifier.KEEP_ID, notification, type) }
            .onFailure {
                Log.w(Kuai.TAG, "Foreground service failed to start", it)
                stopSelf()
            }
    }

    override fun onDestroy() {
        watch?.cancel()
        scope.cancel()
        (application as Kuai).setKeep(false)
        super.onDestroy()
    }
}

/** 通知上的「允许」「拒绝」：交给主机，收回通知；没答成的把原因写回通知。 */
class AnswerReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val host = intent.getStringExtra(Notifier.EXTRA_HOST) ?: return
        val session = intent.getStringExtra(Notifier.EXTRA_SESSION) ?: return
        val ask = intent.getStringExtra(Notifier.EXTRA_ASK) ?: return
        val choice = intent.getStringExtra(Notifier.EXTRA_CHOICE) ?: return
        val tag = intent.getStringExtra(Notifier.EXTRA_TAG) ?: Notifier.tagOf(host, session)
        val kuai = context.applicationContext as Kuai
        kuai.notifier.answering(host, session, ask)
        val pending = goAsync()
        thread(name = "answer") {
            try {
                // App 刚被拉起：核心还在启动、主机还没连上，等一会儿（通知上的按钮发的广播 10 秒内要处理完）
                val deadline = System.currentTimeMillis() + 8_000
                var failure: Throwable? = null
                while (true) {
                    val left = deadline - System.currentTimeMillis()
                    if (left <= 0) break
                    val core = kuai.core
                    if (core == null) {
                        Thread.sleep(300)
                        continue
                    }
                    val done = runCatching { core.answerAsk(host, session, ask, choice, left.toUInt()) }
                    if (done.isSuccess) {
                        failure = null
                        break
                    }
                    failure = done.exceptionOrNull()
                    val connected = kuai.board.hosts.value?.firstOrNull { it.id == host }?.status is HostStatus.Connected
                    if (connected) break
                    Thread.sleep(1500)
                }
                if (failure == null && kuai.core != null) {
                    kuai.notifier.cancel(tag, ask)
                } else {
                    val reason = failure?.reason() ?: context.getString(R.string.not_connected)
                    Log.w(Kuai.TAG, "Could not reply from notification: $reason")
                    kuai.notifier.answerFailed(host, session, ask, reason)
                }
            } finally {
                pending.finish()
            }
        }
    }
}

/** 开机、App 更新后：开着通知就拉起前台服务。 */
class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        when (intent.action) {
            Intent.ACTION_BOOT_COMPLETED, Intent.ACTION_MY_PACKAGE_REPLACED -> (context.applicationContext as Kuai).notifier.sync()
        }
    }
}
