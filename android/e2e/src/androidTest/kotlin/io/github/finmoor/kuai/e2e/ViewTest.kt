package io.github.finmoor.kuai.e2e

import androidx.test.uiautomator.By
import org.junit.Test

/** 看文件：Markdown 的大纲、转图片、PDF、Excel、Word。样例是 run.py 的 `make_docs`。 */
class ViewTest : Flow() {
    /** 从会话的「浏览文件」一路点到 `docs` 里的 `name`。 */
    private fun view(name: String) {
        Host.shell("看文件")
        open()
        tap("看文件")
        see("输入后发送到终端")
        tap("更多")
        tap("浏览文件")
        tapPart("docs")
        tapPart(name)
        reads("刷新", 30)
    }

    @Test
    fun Markdown_点大纲跳过去() {
        view("guide.md")
        see("第 1 节")
        check(!shows("第 12 节")) { "还没跳就看得到最后一节" }
        tap("大纲")
        tap("第 10 节")
        see("第 10 节的内容。")
        // 源文件那一面也行
        tap("源文件")
        see("title: 手册")
        tap("大纲")
        tap("第 9 节")
        see("## 第 9 节")
    }

    @Test
    fun 图片_转了能存回去() {
        view("wide.png")
        reads("240 × 80")
        tap("向右旋转")
        reads("80 × 240")
        check(Host.pixels("code/shop/docs/wide.png") == 240 to 80) { "还没保存就改了文件" }
        tap("保存")
        holds("存回去了") { Host.pixels("code/shop/docs/wide.png") == 80 to 240 }
        gone("保存")
        reads("80 × 240")
    }

    @Test
    fun PDF_翻页_旋转() {
        view("paper.pdf")
        see("1 / 3", 30)
        see("第 1 页")
        scroll(down = true)
        scroll(down = true)
        holds("翻到后面了") { shows("2 / 3") || shows("3 / 3") }
        tap("向右旋转")
        see("第 3 页")
    }

    @Test
    fun Excel_照文件里的格式显示() {
        view("budget.xlsx")
        val table = find(By.descContains("Server room"), "表格", 30)
        check("1,280,000.00" in table.contentDescription) { table.contentDescription }
        // 点到这一格：底部写出全文
        device.click(table.visibleBounds.left + table.visibleBounds.width() * 6 / 10, table.visibleBounds.top + table.visibleBounds.height() / 12)
        see("B2")
        see("1,280,000.00")
    }

    @Test
    fun Word_点大纲跳过去() {
        view("report.docx")
        see("Part 1", 30)
        tap("大纲")
        tap("Part 4")
        holds("跳到了第 4 部分") { shows("Part 4") && !shows("Part 1") }
    }
}
