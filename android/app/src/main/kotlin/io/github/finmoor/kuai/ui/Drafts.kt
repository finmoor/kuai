package io.github.finmoor.kuai.ui

import android.content.Intent
import android.net.Uri
import android.os.SystemClock
import android.util.Log
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.core.net.toUri
import io.github.finmoor.kuai.Kuai
import io.github.finmoor.kuai.front.ImageInput
import java.io.File
import java.security.MessageDigest
import java.util.UUID
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject

/** 输入停了这么久才写盘 */
private const val SETTLE = 400L

/** 会话从列表里没了这么久才当它结束了：主机的常驻进程刚重启时列表可能还不全 */
private const val GRACE = 30_000L

/** 放了这么久的不要了 */
private const val KEEP = 30L * 24 * 3600 * 1000

private const val FILE = "draft.json"

/** 对话输入框里没发出去的：字、图片、文件。只在主线程上动。 */
@Stable
internal class Draft {
    /** 交出去、主机还没收下的一条：这时应用被结束了，也算没发出去 */
    class Handed(val text: String, val picked: List<Picked>)

    /** 要存的 */
    data class Content(val text: String, val picked: List<Picked>)

    var text by mutableStateOf("")
    val picked = mutableStateListOf<Picked>()
    private val handed = mutableStateListOf<Handed>()

    /** 存着的还没读出来时，别处要改的先排着；读出来以后是空的 */
    private var later: MutableList<(String) -> String>? = ArrayList()
    val ready get() = later == null

    private fun change(edit: (String) -> String) {
        later?.add(edit) ?: run { text = edit(text) }
    }

    /** 在后面接一段，中间空一行（同电脑版）。 */
    fun append(more: String) = change { if (it.isBlank()) more else it.trimEnd() + "\n\n" + more }

    /** 没发出去的退回来：之后又写了的排在它后面。 */
    fun restore(before: String) = change { joined(before, it) }

    fun hand(text: String, picked: List<Picked>) = Handed(text, picked).also(handed::add)

    /** 主机收下了，或者没发成（图片、文件[退回来][back]）。 */
    fun settle(one: Handed, back: Boolean) {
        handed.remove(one)
        if (back) picked.addAll(0, one.picked)
    }

    /** 存着的读出来了：等它时打的字、选的排在后面。 */
    fun begin(kept: Content) {
        text = joined(kept.text, text)
        picked.addAll(0, kept.picked)
        val edits = later.orEmpty()
        later = null
        edits.forEach { text = it(text) }
    }

    fun content() = Content((handed.map { it.text } + text).fold("", ::joined), handed.flatMap { it.picked } + picked)

    private fun joined(one: String, two: String) = listOf(one, two).filter { it.isNotBlank() }.joinToString("\n")
}

/**
 * 各对话输入框里没发出去的，按主机、会话（子任务的另算）各存一份：应用在后台被系统结束了，再打开还在。每份一个
 * 目录：[FILE] 写着字和附了什么，图片的字节各存一个文件，别的文件只记地址、留着读它的权限（可能很大）。
 */
internal class Drafts(private val app: Kuai) {
    private class Box(val host: String, val session: String, val sub: String, val draft: Draft) {
        /** 目录的名字 */
        val name = MessageDigest.getInstance("SHA-256").digest("$host\n$session\n$sub".toByteArray()).joinToString("") { "%02x".format(it) }.take(40)

        /** 盘上现在是什么 */
        @Volatile
        var saved = Draft.Content("", emptyList())
        var job: Job? = null
    }

    /** 盘上的一份是谁的、用着哪些文件的地址。[machine]：主机的标识，换了一台电脑登录时编号会撞上 */
    private class Head(val host: String, val machine: String, val session: String, val uris: Set<Uri>)

    private val main = MainScope()
    private val open = HashMap<String, Box>()

    // 以下只在这一个线程上动
    private val disk = Dispatchers.IO.limitedParallelism(1)
    private val dir = File(app.filesDir, "drafts")
    private val heads = HashMap<String, Head>()

    /** 会话不在列表里了的，头一次看到是什么时候 */
    private val gone = HashMap<String, Long>()

    init {
        main.launch(disk) { sweep() }
        main.launch {
            app.board.sessions.collectLatest { hosts ->
                prune(hosts.keys)
                delay(GRACE + 1000)
                prune(hosts.keys)
            }
        }
    }

    /** 主机 [host] 上会话 [session] 的；[sub] 不空的是它的子任务的。 */
    fun of(host: String, session: String, sub: String = ""): Draft {
        val key = Box(host, session, sub, Draft())
        return open.getOrPut(key.name) { key.also(::watch) }.draft
    }

    private fun watch(box: Box) {
        box.job = main.launch {
            box.draft.begin(withContext(disk) { read(box) })
            snapshotFlow { box.draft.content() }.collectLatest {
                if (it == box.saved) return@collectLatest
                delay(SETTLE)
                withContext(disk) { write(box, it) }
            }
        }
    }

    /** 切到后台了，随时会被结束：不等了，马上存。 */
    fun flush() {
        for (box in open.values) {
            if (!box.draft.ready) continue
            val now = box.draft.content()
            main.launch(disk) { write(box, now) }
        }
    }

    // ---------- 读 ----------

    private fun read(box: Box): Draft.Content {
        val head = heads[box.name] ?: return box.saved
        val machine = app.core?.sessionIds(box.host)?.machine.orEmpty()
        if (other(head, machine)) {
            drop(box.name)
            return box.saved
        }
        try {
            val into = File(dir, box.name)
            val json = JSONObject(File(into, FILE).readText())
            val items = json.getJSONArray("items")
            box.saved = Draft.Content(json.getString("text"), List(items.length()) { item(into, items.getJSONObject(it)) })
        } catch (e: Exception) {
            Log.w(Kuai.TAG, "Could not read draft", e)
        }
        return box.saved
    }

    /** 存着的一件；读不出来的也给出来，写着要重新选。 */
    private fun item(into: File, one: JSONObject): Picked {
        val name = one.getString("name")
        val uri = one.optString("uri").takeIf { it.isNotEmpty() }?.toUri()
        if (uri != null) {
            return if (readable(app, uri)) Picked.Doc(uri, name, one.optLong("size", -1).takeIf { it >= 0 }) else Picked.Lost(name, uri)
        }
        val file = one.optString("file")
        val bytes = runCatching { File(into, file).takeIf { file.isNotEmpty() }?.readBytes() }.getOrNull()
        val thumb = bytes?.let(::thumbOf) ?: return Picked.Lost(name, null)
        return Picked.Image(ImageInput(one.getString("mime"), bytes, name), thumb).also { it.file = file }
    }

    // ---------- 写 ----------

    private fun write(box: Box, now: Draft.Content) {
        if (now == box.saved) return
        try {
            if (now.text.isBlank() && now.picked.isEmpty()) drop(box.name) else save(box, now)
            box.saved = now
        } catch (e: Exception) {
            Log.w(Kuai.TAG, "Could not save draft", e)
        }
    }

    private fun save(box: Box, now: Draft.Content) {
        val into = File(dir, box.name).apply { mkdirs() }
        val before = heads[box.name]
        val uris = HashSet<Uri>()
        val files = hashSetOf(FILE)
        val items = JSONArray()
        for (one in now.picked) {
            items.put(
                when (one) {
                    is Picked.Image -> {
                        if (one.file.isEmpty() || !File(into, one.file).exists()) one.file = store(into, one.input.data)
                        files += one.file
                        JSONObject().put("name", one.input.name).put("mime", one.input.mime).put("file", one.file)
                    }
                    is Picked.Doc -> {
                        uris += one.uri
                        if (before?.uris?.contains(one.uri) != true) hold(one.uri)
                        JSONObject().put("name", one.name).put("uri", one.uri.toString()).put("size", one.size ?: -1)
                    }
                    is Picked.Lost -> {
                        one.uri?.let { uris += it }
                        JSONObject().put("name", one.name).put("uri", one.uri?.toString().orEmpty())
                    }
                },
            )
        }
        val machine = app.core?.sessionIds(box.host)?.machine.orEmpty().ifEmpty { before?.machine.orEmpty() }
        val json = JSONObject()
            .put("host", box.host).put("machine", machine).put("session", box.session)
            .put("at", System.currentTimeMillis())
            .put("text", now.text).put("items", items)
        // 写到一半被结束了，原来那份还在
        val next = File(into, "$FILE.new")
        next.writeText(json.toString())
        check(next.renameTo(File(into, FILE))) { "rename failed" }
        heads[box.name] = Head(box.host, machine, box.session, uris)
        into.listFiles()?.forEach { if (it.name !in files) it.delete() }
        release(before)
    }

    /** 一张图存成一个文件，回它的名字；存不下的是空的，读回来时写着要重新选。 */
    private fun store(into: File, bytes: ByteArray): String = try {
        UUID.randomUUID().toString().also { File(into, it).writeBytes(bytes) }
    } catch (e: Exception) {
        Log.w(Kuai.TAG, "Could not save draft image", e)
        ""
    }

    private fun drop(name: String) {
        File(dir, name).deleteRecursively()
        gone.remove(name)
        release(heads.remove(name))
    }

    // ---------- 读文件的权限 ----------

    /** 重开应用以后还读得了。有的来源不给，那时写着要重新选。 */
    private fun hold(uri: Uri) {
        runCatching { app.contentResolver.takePersistableUriPermission(uri, Intent.FLAG_GRANT_READ_URI_PERMISSION) }
            .onFailure { Log.w(Kuai.TAG, "Could not keep access to an attachment", it) }
    }

    /** [before] 用着的，现在哪一份都不用了就放掉：系统给每个应用留的个数有限。 */
    private fun release(before: Head?) = before?.uris.orEmpty().forEach(::release)

    private fun release(uri: Uri) {
        if (heads.values.any { uri in it.uris }) return
        runCatching { app.contentResolver.releasePersistableUriPermission(uri, Intent.FLAG_GRANT_READ_URI_PERMISSION) }
    }

    // ---------- 清理 ----------

    /** 启动时看一遍：读不出来的、太久的删掉，记下别的是谁的。 */
    private fun sweep() {
        val now = System.currentTimeMillis()
        dir.listFiles()?.forEach { one ->
            val json = runCatching { JSONObject(File(one, FILE).readText()) }.getOrNull()
            if (json == null || now - json.optLong("at") > KEEP) {
                one.deleteRecursively()
                return@forEach
            }
            val items = json.optJSONArray("items") ?: JSONArray()
            val uris = (0 until items.length()).mapNotNullTo(HashSet()) { at ->
                items.optJSONObject(at)?.optString("uri")?.takeIf { it.isNotEmpty() }?.toUri()
            }
            heads[one.name] = Head(json.optString("host"), json.optString("machine"), json.optString("session"), uris)
        }
        app.contentResolver.persistedUriPermissions.forEach { release(it.uri) }
    }

    /** 会话已经不在的删掉。 */
    private suspend fun prune(hosts: Set<String>) {
        val dropped = withContext(disk) {
            val over = ArrayList<String>()
            for (host in hosts) {
                val mine = heads.filterValues { it.host == host }.ifEmpty { null } ?: continue
                val now = app.core?.sessionIds(host) ?: continue
                for ((name, head) in mine) {
                    when {
                        other(head, now.machine) -> over += name
                        head.session in now.ids -> gone.remove(name)
                        SystemClock.elapsedRealtime() - gone.getOrPut(name) { SystemClock.elapsedRealtime() } >= GRACE -> over += name
                    }
                }
            }
            over.onEach(::drop)
        }
        // 还开着的那一页照旧能写，只是不再存
        dropped.forEach { open.remove(it)?.job?.cancel() }
    }

    private fun other(head: Head, machine: String) = head.machine.isNotEmpty() && machine.isNotEmpty() && head.machine != machine
}
