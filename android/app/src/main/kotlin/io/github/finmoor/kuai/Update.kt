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
import org.json.JSONArray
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
 * `releases/latest`（每次启动问一次，之后距上次问成超过 6 小时再问；设置里可以关；调试版不自动问），比自己
 * 新就在首页顶栏显示小牌。设置里选了预览通道的，标成 Pre-release 的预览版（`2.25.0-preview.3`）也算。连着 WLAN（不计流量的网络）时先在后台下好、校验好（设置里可以关），小牌改成
 * 「安装更新」。点「更新」：没有「安装未知应用」权限的先说明、去系统设置里允许，回来接着下；下到缓存目录，
 * 和 GitHub 给附件记的 SHA-256（`digest`）对一遍，交给系统的安装程序：确认、安装，装好了它给「打开」。
 * 不用 PackageInstaller 会话：自己更新自己时装完进程被结束，系统什么也不显示，像闪退。
 */
class Updater(private val app: Kuai) {
    data class Release(
        val version: String,
        /** 安卓版的改动，已去掉平台前缀 */
        val phone: List<String>,
        /** 别的改动（电脑版和主机） */
        val other: List<String>,
        /** 发布页 */
        val page: String,
        val url: String,
        val size: Long,
        val sha256: String?,
        /** 中文的发布说明在哪（附件），3.6.0 起有 */
        val chinese: String?,
    )

    sealed interface Phase {
        data object Idle : Phase
        data class Downloading(val done: Long, val total: Long) : Phase
        /** 下好了、校验过了，等人点「安装」（在 WLAN 下自动下的） */
        data object Ready : Phase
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
    /** 下好、校验过的安装包 */
    private var downloaded: File? = null
    /** 这次下载下完直接装（点了「更新」）；在 WLAN 下自动下的只下好 */
    private var installAfter = false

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
    /** 点了「跳过此版本」的版本 */
    private val _skipped = MutableStateFlow(prefs.getString(SKIPPED, null))
    val skipped: StateFlow<String?> = _skipped
    /** 设置：启动时及每 6 小时检查 */
    private val _autoCheck = MutableStateFlow(prefs.getBoolean(AUTO_CHECK, true))
    val autoCheck: StateFlow<Boolean> = _autoCheck
    /** 设置：连着 WLAN 时有新版先在后台下好 */
    private val _wifiDownload = MutableStateFlow(prefs.getBoolean(WIFI_DOWNLOAD, true))
    val wifiDownload: StateFlow<Boolean> = _wifiDownload
    /** 设置：更新通道，预览版也要 */
    private val _preview = MutableStateFlow(keptPreview())
    val preview: StateFlow<Boolean> = _preview
    /** 要拉起的系统安装程序：由显示着的界面拉起，见 [launched] */
    val confirm = MutableStateFlow<Intent?>(null)

    init {
        scope.launch { cleanCache() }
    }

    /** 回到前台：到时间了就问一次；从设置里允许了安装回来的接着下、接着装。 */
    fun foreground() {
        when (_phase.value) {
            Phase.NeedPermission -> if (canInstall()) {
                val apk = downloaded
                if (apk != null && apk.isFile) install(apk) else start(install = true)
            }
            Phase.Installing -> if (launched) {
                launched = false
                _phase.value = if (downloaded?.isFile == true) Phase.Ready else Phase.Idle
            }
            else -> {}
        }
        if (debuggable || !_autoCheck.value) return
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
                val found = latest()?.let(::inChinese)
                val now = System.currentTimeMillis()
                checkedAt = now
                // 正在下、正在装的那一版不换掉
                if (_phase.value == Phase.Idle || _phase.value is Phase.Failed) _release.value = found
                _check.value = Check.Done(now)
                autoDownload()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                Log.w(Kuai.TAG, "Update check failed", e)
                _check.value = Check.Failed(e.reason())
            }
        }
    }

    /** 「跳过此版本」：这一版不再在首页提示（设置里照样能更新）。 */
    fun skip() {
        val version = _release.value?.version ?: return
        prefs.edit().putString(SKIPPED, version).apply()
        _skipped.value = version
        if (_phase.value == Phase.NeedPermission || _phase.value is Phase.Failed) _phase.value = Phase.Idle
    }

    fun setAutoCheck(on: Boolean) {
        prefs.edit().putBoolean(AUTO_CHECK, on).apply()
        _autoCheck.value = on
    }

    fun setWifiDownload(on: Boolean) {
        prefs.edit().putBoolean(WIFI_DOWNLOAD, on).apply()
        _wifiDownload.value = on
        if (on) autoDownload()
    }

    /** 没选过的，装着预览版就接着收预览版；记下来，以后更新到正式版了也还收。 */
    private fun keptPreview(): Boolean {
        val kept = prefs.contains(PREVIEW)
        if (!kept && '-' in current) prefs.edit().putBoolean(PREVIEW, true).apply()
        return prefs.getBoolean(PREVIEW, false)
    }

    /** 换更新通道：照原来的通道找到的不再提，下到一半的不下了，马上照新的问一遍。 */
    fun setPreview(on: Boolean) {
        if (_preview.value == on) return
        prefs.edit().putBoolean(PREVIEW, on).apply()
        _preview.value = on
        checking?.cancel()
        checking = null
        job?.cancel()
        job = null
        downloaded = null
        _phase.value = Phase.Idle
        _release.value = null
        check()
    }

    /** 能装应用（「安装未知应用」允许了 Kuai）。没有的先说明，再 [allowInstalls]。 */
    fun canInstall(): Boolean = app.packageManager.canRequestPackageInstalls()

    /**
     * 点了「更新」「安装」：下好了的直接装，没下的下载、装。没权限的不动（界面先说明、[allowInstalls]）。
     */
    fun update() {
        if (_release.value == null || job?.isActive == true) return
        if (!canInstall()) return
        val apk = downloaded
        if (_phase.value == Phase.Ready && apk != null && apk.isFile) {
            install(apk)
            return
        }
        start(install = true)
    }

    /** 打开系统设置里「安装未知应用」的 Kuai 那一页；回到 Kuai 时（[foreground]）允许了就接着下载、安装。 */
    fun allowInstalls(context: Context) {
        if (_release.value != null) _phase.value = Phase.NeedPermission
        val intent = Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:${app.packageName}"))
        runCatching { context.startActivity(intent) }.onFailure {
            Log.w(Kuai.TAG, "Could not open installation permission settings", it)
        }
    }

    /** 取消下载；从等权限回来的同样回到没开始。 */
    fun cancel() {
        job?.cancel()
        job = null
        _phase.value = if (downloaded?.isFile == true) Phase.Ready else Phase.Idle
    }

    /** 有新版、没跳过、连着 WLAN、开着自动下载：在后台下好，等人点「安装」。 */
    private fun autoDownload() {
        val release = _release.value ?: return
        if (!_wifiDownload.value || release.version == _skipped.value) return
        if (_phase.value != Phase.Idle || job?.isActive == true) return
        val connectivity = app.getSystemService(android.net.ConnectivityManager::class.java) ?: return
        if (connectivity.isActiveNetworkMetered) return
        start(install = false)
    }

    private fun start(install: Boolean) {
        val release = _release.value ?: return
        if (job?.isActive == true) {
            installAfter = installAfter || install
            return
        }
        installAfter = install
        job = scope.launch {
            try {
                val apk = download(release)
                downloaded = apk
                if (installAfter) install(apk) else _phase.value = Phase.Ready
            } catch (e: CancellationException) {
                _phase.value = Phase.Idle
                throw e
            } catch (e: Exception) {
                Log.w(Kuai.TAG, "Update failed", e)
                _phase.value = Phase.Failed(e.reason())
            }
        }
    }

    /** 这条通道最新的版本，没有比这一版新的是空的。正式版问 `releases/latest`（不含预览版），预览版翻最近的发布。 */
    private fun latest(): Release? {
        if (!_preview.value) return parse(JSONObject(ask("releases/latest")), preview = false)
        val list = JSONArray(ask("releases?per_page=30"))
        return (0 until list.length()).mapNotNull { parse(list.getJSONObject(it), preview = true) }
            .reduceOrNull { best, one -> if (newer(one.version, best.version)) one else best }
    }

    /** 界面是中文的，要点换成附件里中文的那份（和英文逐条对应）；没有、取不到照旧用英文的。 */
    private fun inChinese(release: Release): Release {
        val url = release.chinese
        if (url == null || app.resources.configuration.locales[0].language != "zh") return release
        val (phone, other) = try {
            split(read(open(url)))
        } catch (e: IOException) {
            Log.w(Kuai.TAG, "Could not read the Chinese release notes", e)
            return release
        }
        return if (phone.isEmpty() && other.isEmpty()) release else release.copy(phone = phone, other = other)
    }

    /** 发布说明里的要点：手机的、别的。 */
    private fun split(text: String): Pair<List<String>, List<String>> {
        val (phone, other) = notes(text).partition(phonePrefix::containsMatchIn)
        return phone.map { it.replaceFirst(phonePrefix, "") } to other
    }

    private fun ask(path: String): String {
        val conn = open("$API/repos/$REPO/$path")
        conn.setRequestProperty("Accept", "application/vnd.github+json")
        return read(conn)
    }

    private fun read(conn: HttpURLConnection): String {
        try {
            if (conn.responseCode != HttpURLConnection.HTTP_OK) throw IOException("HTTP ${conn.responseCode}")
            return conn.inputStream.bufferedReader().use { it.readText() }
        } finally {
            conn.disconnect()
        }
    }

    /** 比这一版新、带着安卓的附件才算，否则是空的。 */
    private fun parse(json: JSONObject, preview: Boolean): Release? {
        val version = json.getString("tag_name").removePrefix("v")
        if (json.optBoolean("draft")) return null
        if (!preview && (json.optBoolean("prerelease") || '-' in version)) return null
        if (!newer(version, current)) return null
        val assets = json.getJSONArray("assets")
        val name = "kuai-android-$version.apk"
        val all = (0 until assets.length()).map { assets.getJSONObject(it) }
        val asset = all.firstOrNull { it.optString("name") == name } ?: return null
        val (phone, other) = split(json.optString("body"))
        return Release(
            version = version,
            phone = phone,
            other = other,
            chinese = all.firstOrNull { it.optString("name") == CHINESE_NOTES }?.optString("browser_download_url"),
            page = json.optString("html_url").ifEmpty { "https://github.com/$REPO/releases/tag/v$version" },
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
        private const val CHINESE_NOTES = "release-notes.zh-CN.md"
        private const val SKIPPED = "skipped"
        private const val AUTO_CHECK = "auto_check"
        private const val WIFI_DOWNLOAD = "wifi_download"
        private const val PREVIEW = "preview"
        private const val CHECK_EVERY = 6 * 3600_000L
        /** 没问成的，过这么久回到前台再问 */
        private const val RETRY_AFTER = 10 * 60_000L
        /** 3.2.0 及更早版本的发布说明使用中文前缀。 */
        private val phonePrefix = Regex("""^(?:Android:|安卓：)\s*""")

        /** 源代码 */
        const val SOURCE = "https://github.com/$REPO"

        /** [a] 比 [b] 新：按数字比，预览版（`2.25.0-preview.3`）排在同号的正式版前面。 */
        fun newer(a: String, b: String): Boolean {
            val pairs = order(a).zip(order(b))
            val (x, y) = pairs.firstOrNull { (x, y) -> x != y } ?: return false
            return x > y
        }

        private fun order(version: String): List<Int> {
            val number = version.substringBefore('-').split(".").map { it.toIntOrNull() ?: 0 }
            val preview = when ('-' in version) {
                true -> version.substringAfterLast('.').toIntOrNull() ?: 0
                false -> Int.MAX_VALUE
            }
            return List(3) { number.getOrElse(it) { 0 } } + preview
        }

        /** 发布说明（Markdown）里最外层的要点：`- `、`* ` 开头的行，去掉加粗、代码、链接的记号。 */
        fun notes(body: String): List<String> = body.lines()
            .mapNotNull { it.removePrefix("- ").takeIf { s -> s != it } ?: it.removePrefix("* ").takeIf { s -> s != it } }
            .map { line ->
                line.replace(Regex("""\[([^\]]*)]\([^)]*\)"""), "$1").replace("**", "").replace("`", "").trim()
            }
            .filter { it.isNotEmpty() }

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
