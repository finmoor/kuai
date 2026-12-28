package io.github.finmoor.kuai.e2e

import org.junit.Test

/** 连线：断了、恢复、切到后台、应用被结束。 */
class LineTest : Flow() {
    @Test
    fun 断线再恢复_自己连上_还能发() {
        val term = Host.chat("第一句话")
        open()
        tap("第一句话")
        reads("收到：第一句话")
        Host.line(false)
        Thread.sleep(3000)
        Host.line(true)
        // 刚接上的几秒里会话先当终端再换回对话：这时打的字不能丢
        type("线好了")
        Thread.sleep(5000)
        holds("刚接上时打的字还在") { box().text == "线好了" }
        tap("发送")
        reads("收到：线好了", 40)
        check(Host.said(term).lines().count { it.endsWith("线好了") } == 1) { "发了不止一次：${Host.said(term)}" }
    }

    @Test
    fun 在后台时断线_回来自己连上() {
        val term = Host.chat("第一句话")
        open()
        tap("第一句话")
        reads("收到：第一句话")
        device.pressHome()
        Host.line(false)
        Thread.sleep(4000)
        Host.line(true)
        Host.kuai("session", "send", term, "电脑上说的", "--wait")
        open()
        reads("收到：电脑上说的", 40)
    }

    @Test
    fun 应用被系统结束_重新打开_会话还在() {
        Host.chat("第一句话")
        open()
        tap("第一句话")
        reads("收到：第一句话")
        device.pressHome()
        Host.stopApp()
        open()
        tap("第一句话")
        reads("收到：第一句话")
    }

    @Test
    fun 打开时电脑连不上_说清楚_连得上了自己好() {
        Host.chat("第一句话")
        Host.line(false)
        open()
        reads("无法连接", 60)
        Host.line(true)
        see("第一句话", 90)
    }
}
