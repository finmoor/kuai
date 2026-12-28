package io.github.finmoor.kuai.e2e

import androidx.test.uiautomator.By
import org.junit.Test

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
