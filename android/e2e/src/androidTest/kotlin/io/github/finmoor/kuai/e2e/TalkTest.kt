package io.github.finmoor.kuai.e2e

import androidx.test.uiautomator.By
import org.junit.Assert.assertTrue
import org.junit.Test

/** 对话：看、发、停、批准、提问、草稿、子任务。 */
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

    /** 字独占一行：点进去不跳，点打字的地方、按钮之间的空白都是打字，不会碰到下面的模型。 */
    @Test
    fun 点输入框和按钮之间的空白_都是打字() {
        Host.chat("第一句话")
        enter("第一句话")
        holds("输入框能用了", 40) { box().isEnabled }
        val plus = see("添加图片或文件").visibleBounds
        assertTrue("字在按钮上面", box().visibleBounds.centerY() < plus.top)
        val send = see("发送").visibleBounds
        // 圆环左边一点：按钮之间的空白
        device.click(send.left - (send.width() * 1.6).toInt(), send.centerY())
        holds("点空白就能打字") { box().isFocused }
        box().text = "写着的字"
        device.click(box().visibleBounds.centerX(), box().visibleBounds.centerY())
        holds("还在输入框里") { box().isFocused && !shows("思考深度") }
        tap("发送")
        reads("收到：写着的字")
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
    fun 没发出去的话_主对话和子任务的各算各的_转屏_应用被结束都还在() {
        Host.chat("spawn kuaihelper", "派活")
        open()
        tap("派活")
        type("主对话的")
        // 键盘开着时子任务那一行收起来了
        device.pressBack()
        tapPart("kuaihelper · ")
        see("给子任务发消息 · @ 文件")
        type("子任务的")
        try {
            device.setOrientationLandscape()
            holds("转屏以后还在", 30) { box().text == "子任务的" }
        } finally {
            device.setOrientationPortrait()
        }
        reopen()
        // 系统有时记着停在哪一页，有时从首页开始
        val side = "子任务的"
        holds("回到这个会话", 30) { shows(side) || mentions("kuaihelper · ") || run { if (shows("派活")) tap("派活"); false } }
        if (shows(side)) {
            tap("返回")
            holds("主对话的还在") { box().text == "主对话的" }
        } else {
            holds("主对话的还在") { box().text == "主对话的" }
            tapPart("kuaihelper · ")
            holds("子任务的还在") { box().text == side }
        }
    }

    @Test
    fun 子任务的对话_能发消息_能停下() {
        val term = Host.chat("spawn kuaihelper", "派活")
        open()
        tap("派活")
        tapPart("kuaihelper · ")
        see("给子任务发消息 · @ 文件")
        type("看看 b.txt")
        send()
        holds("话到了子任务那里") { "看看 b.txt" in Host.side(term, "kuaihelper") }
        check("看看 b.txt" !in Host.said(term)) { "发到主对话去了" }
        tap("停止")
        holds("子任务停下了") { "interrupted" in Host.side(term, "kuaihelper") }
    }

    /** 程序列的步骤：输入框上面写着做到哪一步，点开是整份清单，停下了就收走。 */
    @Test
    fun 步骤写在输入框上面_点开是清单_停下了收走() {
        Host.chat("endless steps", "列步骤")
        open()
        tap("列步骤")
        see("1/3")
        check(!shows("写说明")) { "没点就展开了" }
        tap("补测试")
        see("写说明")
        tap("停止")
        holds("收走了") { !shows("1/3") && !shows("写说明") }
    }

    /** 顶栏上有会话号；发给另一个会话的，那边是一张卡片，答完送回来，点会话号到对方那里。 */
    @Test
    fun 会话之间发消息_卡片上点会话号过去() {
        val (near, far) = Host.chat("第一句话", "这边") to Host.chat("第二句话", "那边")
        val (ours, theirs) = Host.number(near) to Host.number(far)
        Host.ask(near, theirs, "字段定了没有")
        open()
        tap("这边")
        reads(ours)
        // 替身照着说一遍，卡片的抬头滚到上面去了
        upTo(theirs)
        tap(theirs)
        reads("字段定了没有")
        reads(theirs)
        upTo(ours)
        see(ours)
    }

    @Test
    fun 问了不等的提问_只答一题_收起来照常发话() {
        val term = Host.codex("备份")
        open()
        tap("备份")
        holds("替身起来了") { "Ask Codex" in Host.screen(term) }
        Host.enter(term, "/ask")
        see("每天几点备份？")
        Thread.sleep(1200)
        tap("网络硬盘")
        tap("提交")
        holds("终端里剩两题") { "? 2 questions" in Host.screen(term) }
        gone("网络硬盘")
        tap("稍后")
        see("2 个提问待回答")
        type("先别删旧的")
        tap("发送")
        reads("收到：先别删旧的")
        // 点开，照样能答
        tap("2 个提问待回答")
        Thread.sleep(1200)
        tap("中午")
        tap("提交")
        holds("终端里剩一题") { "? 1 question" in Host.screen(term) }
    }

    @Test
    fun 提问里选其他_就在它下面写答案() {
        val term = Host.codex("备份")
        open()
        tap("备份")
        holds("替身起来了") { "Ask Codex" in Host.screen(term) }
        Host.enter(term, "/ask")
        see("每天几点备份？")
        Thread.sleep(1200)
        device.findObjects(By.text("其他")).first().click()
        holds("光标在「其他」下面") { box().isFocused }
        // 键盘弹起来，卡片跟着挪：停稳了再点
        Thread.sleep(1200)
        shot("选了其他")
        // 还没写就交：说清楚
        tap("提交")
        reads("请填写答案")
        box().text = "存到 NAS"
        tap("提交")
        holds("终端里剩两题") { "? 2 questions" in Host.screen(term) }
    }

    @Test
    fun 只有小标题的思考_写成一行() {
        val term = Host.codex("想一想")
        open()
        tap("想一想")
        holds("替身起来了") { "Ask Codex" in Host.screen(term) }
        Host.enter(term, "/think")
        reads("想好了")
        // 没做完的一轮：几个标题和命令并成一行，写最新的一个
        Host.enter(term, "/ask")
        tap("稍后")
        Host.enter(term, "/think")
        reads("Planning the summary")
        check(!mentions("**") && !mentions("Checking the disk")) { "几个小标题没有并成一行" }
    }

    @Test
    fun 认不出的框_看着画面按键() {
        Host.chat("第一句话")
        open()
        tap("第一句话")
        reads("收到：第一句话")
        type("/mobile")
        send()
        see("Get the Claude app on your phone", 30)
        see("终端画面")
        shot("认不出的框")
        tap("Esc")
        gone("终端画面")
        type("接着说")
        send()
        reads("收到：接着说")
    }

    /** 旁问：答案在输入框上方的卡片里，不进对话；能追问、翻前一条，等确认时收成一行。 */
    @Test
    fun 干活时用btw问一句_答案在卡片里() {
        val term = Host.chat("第一句话")
        enter("第一句话")
        type("slow 慢慢来")
        send()
        see("停止")
        type("/btw 第一个")
        send()
        reads("旁边答：第一个", 30)
        shot("旁问")
        tap("追问")
        holds("填好了命令") { box().text.startsWith("/btw") }
        type("/btw 第二个")
        send()
        reads("旁边答：第二个", 30)
        see("交给子任务")
        tap("上一条")
        reads("旁边答：第一个")
        gone("交给子任务")
        tap("下一条")
        reads("旁边答：第二个")
        gone("停止", 30)
        holds("不进对话") { "/btw" !in Host.said(term) }
        Host.enter(term, "run: echo hi")
        see("允许运行命令？", 30)
        holds("收成一行") { !mentions("旁边答：") }
        shot("旁问收起")
        tap("第二个")
        reads("旁边答：第二个")
        tap("关闭")
        gone("第二个")
        answer("批准")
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
