package io.github.finmoor.kuai

import android.content.Context
import android.content.Intent
import android.content.pm.ApplicationInfo
import android.net.Uri
import android.provider.Settings
import android.util.Log
import androidx.core.content.FileProvider
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import org.json.JSONObject
import java.io.File
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest

/**
 * 检查更新、下载安装新版。
 *
 * 版本和电脑版一起发在 GitHub Releases 上，附件 `kuai-android-<版本>.apk`。打开应用时问
 * `releases/latest`（每次启动问一次，之后距上次问成超过 6 小时再问；调试版不自动问），比自己新就在首页显示卡片。
 * 点「更新」：没有「安装未知应用」权限的先去系统设置里允许，回来接着下；下到缓存目录，和 GitHub
 * 给附件记的 SHA-256（`digest`）对一遍，交给系统的安装程序：确认、安装，装好了它给「打开」。
 * 不用 PackageInstaller 会话：自己更新自己时装完进程被结束，系统什么也不显示，像闪退。
 */
class Updater(private val app: Kuai) {
    data class Release(
        val version: String,
        val notes: List<String>,
        val url: String,
        val size: Long,
        val sha256: String?,
    )

    sealed interface Phase {
        data object Idle : Phase
        data class Downloading(val done: Long, val total: Long) : Phase
        /** 等人去系统设置里允许 Kuai 安装应用 */
        data object NeedPermission : Phase
        data object Installing : Phase
        data class Failed(val reason: String) : Phase
    }

    sealed interface Check {
        data object Idle : Check
        data object Running : Check
        data class Done(val at: Long) : Check
        data class Failed(val reason: String) : Check
    }

    private val prefs = app.getSharedPreferences("update", Context.MODE_PRIVATE)
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val debuggable = (app.applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE) != 0
    private var job: Job? = null
    private var checking: Job? = null
    private var lastTry = 0L
    /** 这次启动以来上次问成的时刻，0 是还没问成过 */
    private var checkedAt = 0L
    /** 拉起了系统的安装程序：再回到应用说明没装（取消了或失败了，装成了这个进程已被结束） */
    private var launched = false

    val current: String = runCatching {
        app.packageManager.getPackageInfo(app.packageName, 0).versionName
    }.getOrNull() ?: "0"

    /** 比这一版新的版本，没有是空的 */
    private val _release = MutableStateFlow<Release?>(null)
    val release: StateFlow<Release?> = _release
    private val _phase = MutableStateFlow<Phase>(Phase.Idle)
    val phase: StateFlow<Phase> = _phase
    private val _check = MutableStateFlow<Check>(Check.Idle)
    val check: StateFlow<Check> = _check
    /** 首页卡片上点了「稍后」的版本 */
    private val _skipped = MutableStateFlow(prefs.getString(SKIPPED, null))
    val skipped: StateFlow<String?> = _skipped
    /** 要拉起的系统安装程序：由显示着的界面拉起，见 [launched] */
    val confirm = MutableStateFlow<Intent?>(null)

    init {
        scope.launch { cleanCache() }
    }

    /** 回到前台：到时间了就问一次；从设置里允许了安装回来的接着装。 */
    fun foreground() {
        when (_phase.value) {
            Phase.NeedPermission -> if (app.packageManager.canRequestPackageInstalls()) start()
            Phase.Installing -> if (launched) {
                launched = false
                _phase.value = Phase.Idle
            }
            else -> {}
        }
        if (debuggable) return
        val now = System.currentTimeMillis()
        if (now - checkedAt < CHECK_EVERY || now - lastTry < RETRY_AFTER) return
        check()
    }

    /** 问一次 GitHub 有没有新版。 */
    fun check() {
        if (checking?.isActive == true) return
        lastTry = System.currentTimeMillis()
        _check.value = Check.Running
        checking = scope.launch {
            try {
                val found = latest()
                val now = System.currentTimeMillis()
                checkedAt = now
                // 正在下、正在装的那一版不换掉
                if (_phase.value == Phase.Idle || _phase.value is Phase.Failed) _release.value = found
                _check.value = Check.Done(now)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                Log.w(Kuai.TAG, "检查更新失败", e)
                _check.value = Check.Failed(e.reason())
            }
        }
    }

    /** 首页卡片上点了「稍后」：这一版不再在首页提示（设置里照样有）。 */
    fun skip() {
        val version = _release.value?.version ?: return
        prefs.edit().putString(SKIPPED, version).apply()
        _skipped.value = version
        if (_phase.value == Phase.NeedPermission || _phase.value is Phase.Failed) _phase.value = Phase.Idle
    }

    /**
     * 点了「更新」：没权限的先去系统设置（回来时由 [foreground] 接着），有了就下载、安装。
     * [context] 用显示着的界面，从它拉起设置页。
     */
    fun update(context: Context) {
        if (_release.value == null || job?.isActive == true) return
        if (!app.packageManager.canRequestPackageInstalls()) {
            _phase.value = Phase.NeedPermission
            allowInstalls(context)
            return
        }
        start()
    }

    /** 打开系统设置里「安装未知应用」的 Kuai 那一页。 */
    fun allowInstalls(context: Context) {
        val intent = Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:${app.packageName}"))
        runCatching { context.startActivity(intent) }.onFailure {
            Log.w(Kuai.TAG, "打不开安装权限设置", it)
        }
    }

    fun cancel() {
        job?.cancel()
        job = null
        _phase.value = Phase.Idle
    }

    private fun start() {
        val release = _release.value ?: return
        if (job?.isActive == true) return
        job = scope.launch {
            try {
                val apk = download(release)
                install(apk)
            } catch (e: CancellationException) {
                _phase.value = Phase.Idle
                throw e
            } catch (e: Exception) {
                Log.w(Kuai.TAG, "更新失败", e)
                _phase.value = Phase.Failed(e.reason())
            }
        }
    }

    /** 问 `releases/latest`：比这一版新、带着安卓的附件才算，否则是空的。 */
    private fun latest(): Release? {
        val conn = open("$API/repos/$REPO/releases/latest")
        conn.setRequestProperty("Accept", "application/vnd.github+json")
        val json = try {
            if (conn.responseCode != HttpURLConnection.HTTP_OK) throw IOException("HTTP ${conn.responseCode}")
            JSONObject(conn.inputStream.bufferedReader().use { it.readText() })
        } finally {
            conn.disconnect()
        }
        if (json.optBoolean("draft") || json.optBoolean("prerelease")) return null
        val version = json.getString("tag_name").removePrefix("v")
        if (!newer(version, current)) return null
        val assets = json.getJSONArray("assets")
        val name = "kuai-android-$version.apk"
        val asset = (0 until assets.length()).map { assets.getJSONObject(it) }.firstOrNull { it.optString("name") == name }
            ?: return null
        return Release(
            version = version,
            notes = notes(json.optString("body")),
            url = asset.getString("browser_download_url"),
            size = asset.optLong("size"),
            sha256 = asset.optString("digest").takeIf { it.startsWith("sha256:") }?.removePrefix("sha256:"),
        )
    }

    /** 下到缓存目录里，对过校验值。下好过的这一版直接用。 */
    private suspend fun download(release: Release): File {
        val sha256 = release.sha256 ?: throw Problem(app.getString(R.string.update_no_digest))
        val dir = File(app.cacheDir, DIR).apply { mkdirs() }
        val apk = File(dir, "kuai-android-${release.version}.apk")
        if (apk.isFile && hash(apk) == sha256) return apk
        dir.listFiles()?.forEach { it.delete() }
        val part = File(dir, apk.name + ".part")
        _phase.value = Phase.Downloading(0, release.size)
        val conn = open(release.url)
        try {
            if (conn.responseCode != HttpURLConnection.HTTP_OK) throw IOException("HTTP ${conn.responseCode}")
            val total = conn.contentLengthLong.takeIf { it > 0 } ?: release.size
            val digest = MessageDigest.getInstance("SHA-256")
            var done = 0L
            var shown = 0L
            conn.inputStream.use { input ->
                part.outputStream().use { out ->
                    val buf = ByteArray(64 * 1024)
                    while (true) {
                        currentCoroutineContext().ensureActive()
                        val n = input.read(buf)
                        if (n < 0) break
                        out.write(buf, 0, n)
                        digest.update(buf, 0, n)
                        done += n
                        // 每 1% 报一次，进度条走得匀
                        if (done - shown >= total / 100 || done == total) {
                            shown = done
                            _phase.value = Phase.Downloading(done, total)
                        }
                    }
                }
            }
            if (hex(digest.digest()) != sha256) {
                part.delete()
                throw Problem(app.getString(R.string.update_checksum))
            }
        } finally {
            conn.disconnect()
        }
        if (!part.renameTo(apk)) throw IOException("rename ${part.name}")
        return apk
    }

    /** 交给系统的安装程序（经 FileProvider 给出文件），由显示着的界面拉起。 */
    private fun install(apk: File) {
        val uri = FileProvider.getUriForFile(app, "${app.packageName}.files", apk)
        // 只有系统的安装程序接这个动作，不会弹出别的应用让人选
        @Suppress("DEPRECATION")
        val intent = Intent(Intent.ACTION_INSTALL_PACKAGE)
            .setDataAndType(uri, "application/vnd.android.package-archive")
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        launched = false
        _phase.value = Phase.Installing
        confirm.value = intent
    }

    /** 界面拉起了安装程序（[ok] 是拉起成功了）。 */
    fun confirmShown(ok: Boolean) {
        confirm.value = null
        if (ok) {
            launched = true
        } else {
            _phase.value = Phase.Failed(app.getString(R.string.update_no_installer))
        }
    }

    /** 缓存里不比这一版新的安装包删掉（装好以后、换了版本以后）。 */
    private fun cleanCache() {
        File(app.cacheDir, DIR).listFiles()?.forEach { file ->
            val version = file.name.removePrefix("kuai-android-").substringBefore(".apk")
            if (!newer(version, current)) file.delete()
        }
    }

    private fun open(url: String): HttpURLConnection =
        (URL(url).openConnection() as HttpURLConnection).apply {
            connectTimeout = 15_000
            readTimeout = 30_000
            setRequestProperty("User-Agent", "Kuai-Android/$current")
        }

    private fun Exception.reason(): String = when (this) {
        is Problem -> message ?: ""
        is java.net.UnknownHostException, is java.net.SocketTimeoutException, is java.net.ConnectException ->
            app.getString(R.string.update_offline)
        else -> message ?: javaClass.simpleName
    }

    private class Problem(message: String) : Exception(message)

    companion object {
        private const val API = "https://api.github.com"
        private const val REPO = "finmoor/kuai"
        private const val DIR = "update"
        private const val SKIPPED = "skipped"
        private const val CHECK_EVERY = 6 * 3600_000L
        /** 没问成的，过这么久回到前台再问 */
        private const val RETRY_AFTER = 10 * 60_000L
        private const val MAX_NOTES = 6

        /** `a.b.c` 按数字比，[a] 比 [b] 新。 */
        fun newer(a: String, b: String): Boolean {
            val x = a.split(".").map { it.toIntOrNull() ?: 0 }
            val y = b.split(".").map { it.toIntOrNull() ?: 0 }
            for (i in 0 until maxOf(x.size, y.size)) {
                val d = x.getOrElse(i) { 0 } - y.getOrElse(i) { 0 }
                if (d != 0) return d > 0
            }
            return false
        }

        /** 发布说明（Markdown）里最外层的要点：`- `、`* ` 开头的行，去掉加粗、代码、链接的记号。 */
        fun notes(body: String): List<String> = body.lines()
            .mapNotNull { it.removePrefix("- ").takeIf { s -> s != it } ?: it.removePrefix("* ").takeIf { s -> s != it } }
            .map { line ->
                line.replace(Regex("""\[([^\]]*)]\([^)]*\)"""), "$1").replace("**", "").replace("`", "").trim()
            }
            .filter { it.isNotEmpty() }
            .take(MAX_NOTES)

        private fun hash(file: File): String {
            val digest = MessageDigest.getInstance("SHA-256")
            file.inputStream().use { input ->
                val buf = ByteArray(64 * 1024)
                while (true) {
                    val n = input.read(buf)
                    if (n < 0) break
                    digest.update(buf, 0, n)
                }
            }
            return hex(digest.digest())
        }

        private fun hex(bytes: ByteArray) = bytes.joinToString("") { "%02x".format(it) }
    }
}
