package io.github.finmoor.kuai.e2e

import androidx.test.platform.app.InstrumentationRegistry
import org.json.JSONArray
import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.URL

/** 电脑那边：隔离的 kuaid、替身 Claude Code、断得开的 SSH（见 run.py 的 ACTIONS）。 */
object Host {
    private val bridge = InstrumentationRegistry.getArguments().getString("bridge") ?: error("用 run.py 跑")

    private fun call(action: String, ask: JSONObject = JSONObject()): JSONObject {
        val http = URL("http://$bridge/").openConnection() as HttpURLConnection
        http.requestMethod = "POST"
        http.doOutput = true
        http.readTimeout = 90_000
        http.outputStream.use { it.write(ask.put("do", action).toString().toByteArray()) }
        val ok = http.responseCode == 200
        val said = JSONObject((if (ok) http.inputStream else http.errorStream).use { it.readBytes().decodeToString() })
        check(ok) { "$action：${said.optString("error")}" }
        return said
    }

    /** 会话都结束，应用的数据清空，只连着这台电脑。 */
    fun fresh() {
        call("fresh")
    }

    /** 手机到电脑的线：断开、接上。 */
    fun line(up: Boolean) {
        call("line", JSONObject().put("up", up))
    }

    fun kuai(vararg args: String): String = kuai(false, args)

    /** 另一台主机关机、开机。 */
    fun study(up: Boolean) {
        call("study", JSONObject().put("up", up))
    }

    /** 在另一台主机（`ops@server`，叫 study）上跑一条。 */
    fun other(vararg args: String): String = kuai(true, args)

    private fun kuai(other: Boolean, args: Array<out String>): String {
        val said = call("kuai", JSONObject().put("args", JSONArray(args)).put("other", other))
        check(said.getInt("code") == 0) { "kuai ${args.joinToString(" ")}：${said.getString("err")}${said.getString("out")}" }
        return said.getString("out").trim()
    }

    /** 电脑上新建一个对话会话，返回编号。替身：交一句话干一会儿回「收到：…」（见 kuaid 的 native/fake.rs）。 */
    fun chat(first: String, name: String = first): String {
        val term = kuai("session", "new", "-q", "--chat", "替身", "--cwd", "shop", "--name", name, first)
        return term.substringAfterLast('\n').trim()
    }

    /** 替身 Codex 开的一个对话（见 kuaid 的 native/fake_codex.rs），返回编号。 */
    fun codex(name: String): String =
        kuai("session", "new", "-q", "--chat", "替身 Codex", "--cwd", "shop", "--name", name).substringAfterLast('\n').trim()

    /** 会话号（`desk-t001`）。 */
    fun number(term: String): String = JSONObject(kuai("session", "show", term, "--json")).getString("number")

    /** 会话 `from` 发给会话号 `to`，等它答完送回来。 */
    fun ask(from: String, to: String, text: String) {
        kuai("api", "mail.send", JSONObject().put("from", from).put("to", to).put("text", text).put("reply", true).toString())
    }

    /** 在终端里敲一条，回车。 */
    fun enter(term: String, text: String) {
        kuai("session", "send", term, text, "--enter")
    }

    fun screen(term: String): String = kuai("session", "capture", term, "--area", "screen")

    /** 替身收到过的话，一条一行。 */
    fun said(term: String): String = call("said", JSONObject().put("term", term)).getString("out")

    /** 说给它派出去的子任务 `name` 的（记录的原文）。 */
    fun side(term: String, name: String): String =
        call("side", JSONObject().put("term", term).put("name", name)).getString("out")

    /** 电脑上开一个终端，返回编号。 */
    fun shell(name: String): String = kuai("session", "new", "-q", "--cwd", "shop", "--name", name).substringAfterLast('\n').trim()

    /** 手机的相册里放一张图；下载目录里放一个文件。 */
    fun photo(name: String) {
        call("photo", JSONObject().put("name", name))
    }

    fun push(name: String, text: String) {
        call("push", JSONObject().put("name", name).put("text", text))
    }

    fun unpush(name: String) {
        call("unpush", JSONObject().put("name", name))
    }

    /** 应用在后台被系统结束。 */
    fun stopApp() {
        call("stop_app")
    }

    /** 电脑的名字。 */
    fun name(): String = call("name").getString("out")

    /** 临时目录里的一个文件（`code/shop/…`、`fake/config/…`）。 */
    fun read(path: String): String = call("read", JSONObject().put("path", path)).getString("out")

    /** 临时目录里的 `path` 在电脑上的完整路径。 */
    fun place(path: String): String = call("place", JSONObject().put("path", path)).getString("out")

    /** 替身 Claude Code 自己的技能目录里放一个；[other]：在另一台主机上。 */
    fun ownSkill(name: String, other: Boolean = false) {
        call("own_skill", JSONObject().put("name", name).put("other", other))
    }

    /** 记忆关掉，自己加的来源、技能都去掉。 */
    fun bare() {
        call("bare")
    }

    /** 一张 PNG 多宽多高。 */
    fun pixels(path: String): Pair<Int, Int> = call("pixels", JSONObject().put("path", path)).let { it.getInt("width") to it.getInt("height") }

    fun write(path: String, text: String) {
        call("write", JSONObject().put("path", path).put("text", text))
    }
}
