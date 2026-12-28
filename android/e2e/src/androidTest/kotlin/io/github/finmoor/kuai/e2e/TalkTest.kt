package io.github.finmoor.kuai.e2e

import org.junit.Test

/** 对话：看、发、停、批准、草稿、子任务。 */
class TalkTest : Flow() {
    private fun enter(name: String) {
        open()
        tap(name)
        reads("收到：$name")
    }

    /** 确认卡片刚弹出来的一小会儿点了不算（防误点）。 */
    private fun answer(with: String) {
        see("允许运行命令？")
        Thread.sleep(1200)
        tap(with)
        gone("允许运行命令？")
    }

    @Test
    fun 看会话_发一句_收到回复() {
        val term = Host.chat("第一句话")
        enter("第一句话")
        type("再说一句")
        tap("发送")
        reads("收到：再说一句")
        holds("替身收到了") { Host.said(term).endsWith("再说一句") }
        holds("输入框清空了") { box().text != "再说一句" }
    }

    @Test
    fun 正在回复时能停下() {
        val term = Host.chat("第一句话")
        enter("第一句话")
        type("slow 慢慢来")
        tap("发送")
        tap("停止")
        gone("停止")
        holds("替身被打断了") { "interrupted" in Host.said(term) }
        // 停下以后接着说
        type("换一件事")
        tap("发送")
        reads("收到：换一件事")
    }

    @Test
    fun 要确认的命令_能批准_能拒绝() {
        Host.chat("第一句话")
        enter("第一句话")
        type("run: echo hi")
        tap("发送")
        answer("批准")
        holds("替身做了") { "echo hi" in Host.read("fake/config/acts.log") }
        type("run: echo again")
        tap("发送")
        answer("拒绝")
        holds("替身知道被拒绝了") { Host.read("fake/config/acts.log").lines().any { "echo again" in it && it != "echo again" } }
    }

    @Test
    fun 没发出去的话_返回_切到后台_都还在() {
        Host.chat("第一句话")
        enter("第一句话")
        type("还没写完")
        tap("返回")
        tap("第一句话")
        holds("返回再进来还在") { box().text == "还没写完" }
        device.pressHome()
        Thread.sleep(2000)
        open()
        holds("切后台回来还在") { box().text == "还没写完" }
    }

    @Test
    fun 子任务的对话_能发消息_能停下() {
        val term = Host.chat("spawn kuaihelper", "派活")
        open()
        tap("派活")
        tapPart("kuaihelper · ")
        see("给子任务发消息 · @ 文件")
        type("看看 b.txt")
        tap("发送")
        holds("话到了子任务那里") { "看看 b.txt" in Host.side(term, "kuaihelper") }
        check("看看 b.txt" !in Host.said(term)) { "发到主对话去了" }
        tap("停止")
        holds("子任务停下了") { "interrupted" in Host.side(term, "kuaihelper") }
    }

    @Test
    fun 在对话和终端之间切换() {
        Host.chat("第一句话")
        enter("第一句话")
        type("还没写完")
        tap("切换到终端")
        see("输入后发送到终端")
        type("终端里也没写完")
        tap("切换到对话")
        reads("收到：第一句话")
        holds("对话里没发的字还在") { box().text == "还没写完" }
        tap("切换到终端")
        holds("终端里没发的字还在") { box().text == "终端里也没写完" }
    }

    @Test
    fun 搜索对话_点结果进去() {
        Host.chat("苹果树怎么修剪", "修剪")
        Host.chat("葡萄什么时候剪", "葡萄")
        open()
        see("葡萄")
        tap("搜索对话")
        type("苹果树")
        device.pressEnter()
        tapPart("苹果树怎么修剪")
        reads("收到：苹果树怎么修剪")
    }
}
