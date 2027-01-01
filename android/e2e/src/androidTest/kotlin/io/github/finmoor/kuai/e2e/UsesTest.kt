package io.github.finmoor.kuai.e2e

import org.json.JSONObject
import org.junit.Test

/** 主机页的会话占用：列出各个会话，闲着的能休眠，点了打开。 */
class UsesTest : Flow() {
    private fun slept(term: String) = JSONObject(Host.kuai("session", "show", term, "--json")).opt("slept")?.toString().orEmpty() !in listOf("", "null", "false")

    @Test
    fun 主机页的会话占用_休眠_打开会话() {
        val chat = Host.chat("先想想")
        Host.shell("小终端")
        open()
        tap(Host.name(), 40)
        see("添加主机")
        tap(Host.name())
        downTo("会话占用")
        // 内存条下面写着各占多少
        reads("其他程序", 20)
        downTo("小终端")
        see("先想想")
        // 答完闲着了才有「休眠」
        see("休眠", 40)
        shot("会话占用")
        tap("休眠")
        holds("休眠了", 30) { slept(chat) }
        tap("小终端")
        see("输入后发送到终端")
    }
}
