package io.github.finmoor.kuai.e2e

import android.os.SystemClock
import androidx.test.uiautomator.By
import java.util.regex.Pattern
import org.junit.Test

/** 新建会话，和选、拍、附着发。 */
class NewTest : Flow() {
    @Test
    fun 新建对话_选仓库_写首条消息() {
        Host.kuai("repo", "add", "shop")
        open()
        tap("新建会话")
        tap("临时会话")
        find(By.text(Pattern.compile(".*code[/\\\\]shop")), "shop 的目录").click()
        type("新会话的第一句")
        tap("开始")
        reads("收到：新会话的第一句", 30)
        val listed = Host.kuai("session", "list", "--json")
        check(Regex("code[/\\\\]+shop").containsMatchIn(listed)) { listed }
    }

    @Test
    fun 新建对话_一开始就是对话页_第一句已经在上面() {
        open()
        tap("新建会话")
        type("一开始就在的话")
        tap("开始")
        // 从点下去到答完，每一刻不是新建页就是对话页，字一直看得见
        holds("答完了", 40) {
            check(!shows("输入后发送到终端")) { "先露出了终端" }
            mentions("收到：一开始就在的话")
        }
        see("一开始就在的话")
    }

    @Test
    fun 新建会话选的是终端_不换成对话() {
        open()
        tap("新建会话")
        tap("终端")
        tap("开始")
        see("输入后发送到终端", 30)
        // 程序被认出来以后还是终端
        SystemClock.sleep(6000)
        see("输入后发送到终端")
    }

    @Test
    fun 新建终端_敲命令() {
        open()
        tap("新建会话")
        tap("终端")
        // 底下的预设和模型：弹层里最后一张卡片是只开终端，选了不关
        tap("默认模型")
        find(By.text("终端").hasAncestor(By.desc("预设")), "预设里的「终端」").click()
        holds("选上了「终端」") { !shows("思考深度") }
        back()
        tap("开始")
        see("输入后发送到终端", 30)
    }

    @Test
    fun 拍照附在消息里() {
        val term = Host.chat("第一句话")
        open()
        tap("第一句话")
        attach("拍照")
        allow()
        shoot()
        sendWith("看这张照片")
        holds("替身收到了图") { "<image>" in Host.said(term) || "看这张照片" in Host.said(term) }
    }

    @Test
    fun 选图片附在消息里() {
        Host.photo("e2e-photo.png")
        val term = Host.chat("第一句话")
        open()
        tap("第一句话")
        attach("图片")
        pickPhoto()
        sendWith("看这张图")
        holds("替身收到了图") { "看这张图" in Host.said(term) }
    }

    @Test
    fun 选文件附在消息里() {
        Host.push("e2e-notes.txt", "会议记录")
        val term = Host.chat("第一句话")
        open()
        tap("第一句话")
        attach("文件")
        pickFile("e2e-notes.txt")
        reads("e2e-notes")
        sendWith("看这个文件")
        holds("文件的路径给了替身") { "e2e-notes" in Host.said(term) }
    }

    @Test
    fun 没发的字和附件_应用被系统结束_都还在_读不回来的写出来() {
        Host.photo("e2e-photo.png")
        Host.push("e2e-gone.txt", "马上删掉")
        Host.push("e2e-notes.txt", "会议记录")
        val term = Host.chat("第一句话")
        open()
        tap("第一句话")
        reads("收到：第一句话")
        attach("图片")
        pickPhoto()
        see("移除")
        for (name in listOf("e2e-gone.txt", "e2e-notes.txt")) {
            attach("文件")
            pickFile(name)
            see(name)
        }
        type("第一行\n第二行")
        reopen()
        tap("第一句话")
        holds("字还在") { box().text == "第一行\n第二行" }
        holds("三件都在") { device.findObjects(By.desc("移除")).size == 3 && shows("e2e-gone.txt") && shows("e2e-notes.txt") }
        check(!shows("需重新选择")) { "读得回来的写成了读不回来" }

        Host.unpush("e2e-gone.txt")
        reopen()
        tap("第一句话")
        see("需重新选择")
        see("e2e-notes.txt")
        shot("草稿里读不回来的")
        holds("输入框能用了", 40) { box().isEnabled }
        send()
        see("无法读取 e2e-gone.txt")
        check("第二行" !in Host.said(term)) { "少了一件就发出去了" }
        device.findObjects(By.desc("移除"))[1].click()
        gone("e2e-gone.txt")
        send()
        holds("替身都收到了", 30) { Host.said(term).lines().last().let { "第一行⏎第二行" in it && "e2e-notes" in it } }
        reads("收到：第一行", 30)

        // 发出去的不再回来
        reopen()
        tap("第一句话")
        reads("收到：第一行")
        holds("输入框能用了", 40) { box().isEnabled }
        check("第一行" !in box().text && !shows("移除")) { "发出去的又回到了输入框" }
    }

    @Test
    fun 没发成的_字和附件退回输入框() {
        Host.push("e2e-gone.txt", "马上删掉")
        val term = Host.chat("第一句话")
        open()
        tap("第一句话")
        attach("文件")
        pickFile("e2e-gone.txt")
        see("e2e-gone.txt")
        type("看这个文件")
        Host.unpush("e2e-gone.txt")
        send()
        see("无法读取 e2e-gone.txt")
        holds("字和文件都退回来了") { box().text == "看这个文件" && shows("e2e-gone.txt") }
        check("看这个文件" !in Host.said(term)) { "少了文件就发出去了" }
    }

    @Test
    fun 新建会话时附图片() {
        Host.photo("e2e-photo.png")
        open()
        tap("新建会话")
        attach("图片")
        pickPhoto()
        type("带图的第一句")
        tap("开始")
        reads("带图的第一句", 30)
        reads("收到：", 30)
    }

    private fun attach(what: String) {
        tap("添加图片或文件")
        tap(what)
    }

    private fun sendWith(text: String) {
        type(text)
        send()
        reads("收到：", 30)
    }

    /** 系统问要不要给权限：给。 */
    private fun allow() {
        find(By.res("com.android.permissioncontroller", "permission_allow_foreground_only_button"), "相机权限的「使用时允许」").click()
    }

    /** 系统的相机：按快门、用这张。 */
    private fun shoot() {
        val shutter = find(By.res(java.util.regex.Pattern.compile("com.android.camera2:id/shutter_button|.*:id/shutter_button")), "快门", 30)
        Thread.sleep(1500)
        shutter.click()
        find(By.res(java.util.regex.Pattern.compile(".*:id/(done_button|shutter_button_done)")), "用这张", 20).click()
    }

    private fun pickPhoto() {
        // 系统的照片选择器：头一张就是刚推进去的。刚滑上来时点了不算，没选上的再点
        val add = By.text(java.util.regex.Pattern.compile("(添加|完成|Add|Done).*"))
        val photo = By.desc(java.util.regex.Pattern.compile("(照片|Photo).*", java.util.regex.Pattern.DOTALL))
        until("照片选择器里选上一张", 40) {
            device.findObject(photo)?.click()
            device.wait(androidx.test.uiautomator.Until.findObject(add), 3000)
        }.click()
    }

    private fun pickFile(name: String) {
        find(By.textContains(name), "文件选择器里的 $name", 20).click()
    }
}
