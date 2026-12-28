package io.github.finmoor.kuai.e2e

import org.junit.Test

/** 终端：输入、按键栏。终端的画面不在界面树里，照电脑上的画面核对。 */
class TermTest : Flow() {
    private fun screen(term: String) = Host.kuai("session", "capture", term)

    @Test
    fun 输入命令_按键栏_翻上一条() {
        val term = Host.shell("小终端")
        open()
        tap("小终端")
        see("输入后发送到终端")
        type("echo e2e-one")
        tap("发送")
        holds("电脑上运行了") { screen(term).lines().count { it.trim() == "e2e-one" } == 1 }
        tap("Up")
        tap("Enter")
        holds("上键翻出上一条、回车运行") { screen(term).lines().count { it.trim() == "e2e-one" } == 2 }
        tap("返回")
        see("小终端")
    }

    @Test
    fun 按键栏的_Ctrl_C_停下命令() {
        val term = Host.shell("小终端")
        open()
        tap("小终端")
        see("输入后发送到终端")
        type("ping -n 60 127.0.0.1")
        tap("发送")
        holds("在跑") { "TTL" in screen(term) }
        tap("Ctrl+C")
        holds("停下了") { "^C" in screen(term) || "Control-C" in screen(term) }
    }
}
