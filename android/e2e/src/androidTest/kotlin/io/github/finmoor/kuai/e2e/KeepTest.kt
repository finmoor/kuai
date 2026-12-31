package io.github.finmoor.kuai.e2e

import androidx.test.uiautomator.By
import org.junit.Assert.assertTrue
import org.junit.Test

/** 隔这么久，时间算错了看得出来（毫秒） */
private const val AWHILE = 20_000L

/** 会话的收拾、文件和改动、通知、大字号和横屏。 */
class KeepTest : Flow() {
    @Test
    fun 归档_再从已归档里恢复() {
        // 等它回了话再归档
        Host.kuai("session", "new", "-q", "--chat", "替身", "--cwd", "shop", "--name", "第一句话", "--wait", "第一句话")
        open()
        see("第一句话")
        hold("第一句话")
        tap("归档")
        gone("第一句话")
        tapPart("已归档")
        tap("shop")
        tap("第一句话")
        reads("收到：第一句话")
    }

    @Test
    fun 结束并删除会话() {
        Host.chat("第一句话")
        open()
        see("第一句话")
        hold("第一句话")
        tap("结束并删除…")
        tap("结束并删除")
        gone("第一句话")
        holds("电脑上也没了") { "第一句话" !in Host.kuai("session", "list") }
    }

    @Test
    fun 浏览文件_看内容() {
        Host.chat("第一句话")
        open()
        tap("第一句话")
        tap("更多")
        tap("浏览文件")
        tap("README.md")
        reads("第一段说明")
    }

    @Test
    fun 查看改动() {
        Host.write("code/shop/README.md", "# shop\n\n改过的说明。\n")
        Host.chat("第一句话")
        open()
        tap("第一句话")
        tap("更多")
        tap("查看改动")
        reads("README.md")
        tapPart("README.md")
        reads("改过的说明")
    }

    @Test
    fun 等待确认时发通知_压着系统对话框_点通知也进会话() {
        val term = Host.chat("第一句话")
        open()
        tap("开启")
        find(By.res("com.android.permissioncontroller", "permission_allow_button"), "通知权限的「允许」").click()
        // 系统接着问要不要一直在后台运行：不答，它就压在 Kuai 上面
        find(By.pkg("com.android.settings"), "后台运行的对话框")
        device.pressHome()
        Host.kuai("session", "send", term, "run: echo hi")
        device.openNotification()
        find(By.textContains("echo hi"), "通知", 40).click()
        see("允许运行命令？")
    }

    /** 会话闲了一阵才来的确认：通知写的是它来的那一刻，不是会话上次停下的。看着时来的，切出去才补发，也照它来的那一刻。 */
    @Test
    fun 确认的通知_时间是它出现的那一刻() {
        val term = Host.chat("第一句话")
        open()
        tap("开启")
        find(By.res("com.android.permissioncontroller", "permission_allow_button"), "通知权限的「允许」").click()
        find(By.pkg("com.android.settings"), "后台运行的对话框")
        device.pressBack()
        tap("第一句话")
        reads("收到：第一句话")
        device.pressHome()
        Thread.sleep(AWHILE)
        asks(term, "echo first")
        open()
        see("允许运行命令？")
        Thread.sleep(1200)
        tap("批准")
        gone("允许运行命令？")
        // 开着这个会话时来的：不发，切出去还在等才补
        reads("收到：run: echo first")
        Thread.sleep(AWHILE)
        asks(term, "echo second") {
            see("允许运行命令？")
            Thread.sleep(AWHILE)
            device.pressHome()
        }
    }

    /** 让替身问要不要运行 [command]，做完 [before] 以后，通知上写的时间是刚才问的时候。 */
    private fun asks(term: String, command: String, before: () -> Unit = {}) {
        val asked = System.currentTimeMillis()
        Host.kuai("session", "send", term, "run: $command")
        before()
        val shown = until("「$command」的通知", 40) { posted(command) }
        assertTrue("差了 ${(shown - asked) / 1000} 秒", shown - asked in -2000..AWHILE / 2)
    }

    /** 写着 [part] 的那条通知上的时间；没有是空的。 */
    private fun posted(part: String): Long? =
        device.executeShellCommand("dumpsys notification --noredact").split("NotificationRecord(")
            .firstOrNull { "pkg=$KUAI " in it && part in it }
            ?.let { Regex("""\bwhen=(\d+)""").find(it) }?.groupValues?.get(1)?.toLong()

    @Test
    fun 字号调到最大_横屏_照样能发() {
        val term = Host.chat("第一句话")
        try {
            device.executeShellCommand("settings put system font_scale 2.0")
            open()
            tap("第一句话")
            reads("收到：第一句话")
            type("大字")
            tap("发送")
            reads("收到：大字")
            shot("大字号")
            device.setOrientationLandscape()
            type("横屏")
            tap("发送")
            holds("替身收到了") { Host.said(term).endsWith("横屏") }
            shot("横屏")
        } finally {
            device.executeShellCommand("settings put system font_scale 1.0")
            device.setOrientationPortrait()
        }
    }
}
