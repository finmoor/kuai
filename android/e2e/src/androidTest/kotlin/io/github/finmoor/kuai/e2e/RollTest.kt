package io.github.finmoor.kuai.e2e

import androidx.test.uiautomator.By
import org.json.JSONObject
import org.junit.Test

/** 主机名单：从手机上添加另一台主机，允许、不允许它连接其他主机，答复它的请求，移除。 */
class RollTest : Flow() {
    /** 另一台自己听到的：它能不能连接其他主机（`login`、`none`）。 */
    private fun pass(): String {
        val status = JSONObject(Host.other("api", "sync.status", "{}"))
        return status.optJSONObject("passes")?.optString(status.getString("me")).orEmpty()
    }

    private fun boxed(name: String, text: String) {
        val at = until("$name 的输入框") {
            val label = see(name)
            device.findObjects(By.clazz("android.widget.EditText")).filter { it.visibleBounds.centerY() > label.visibleBounds.top }.minByOrNull { it.visibleBounds.centerY() }
        }
        at.click()
        at.text = text
    }

    /** study 的主机页：标题点开主机列表，再点它那一张（当前这台，点了看它）。 */
    private fun page() {
        tap("study")
        see("添加主机")
        tap("study")
    }

    @Test
    fun 添加一台主机_拨开关_答复请求_移除() {
        open()
        tap(Host.name(), 40)
        tap("添加主机")
        tap("SSH 连接")
        boxed("主机地址", "server")
        boxed("用户名", "ops")
        boxed("密码", "hunter")
        tap("连接")
        // 切到新加的那台；默认不可连接其他主机
        see("study", 40)
        holds("默认不允许", 40) { pass() == "none" }

        page()
        downTo("可连接其他主机")
        reads("仅供其他主机连接")
        tap("可连接其他主机")
        see("允许 study 连接其他主机？")
        tap("允许")
        reads("可连接名单中的所有主机", 30)
        holds("允许了", 40) { pass() == "login" }
        tap("可连接其他主机")
        tap("不允许")
        holds("不允许了", 40) { pass() == "none" }
        back()

        // 它请求：首页上能答
        Host.other("api", "host.ask", "{}")
        see("study 请求连接其他主机", 40)
        tap("允许")
        gone("study 请求连接其他主机")
        holds("又允许了", 40) { pass() == "login" }

        page()
        downTo("移除主机…")
        tap("移除主机…")
        see("移除 study？")
        tap("移除主机")
        gone("study", 30)
        val state = JSONObject(Host.kuai("api", "state.get", "{}"))
        check((state.optJSONArray("servers")?.length() ?: 0) == 0) { "名单里还有：$state" }
    }
}
