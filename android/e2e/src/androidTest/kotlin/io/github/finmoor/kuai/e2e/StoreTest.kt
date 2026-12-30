package io.github.finmoor.kuai.e2e

import org.json.JSONObject
import org.junit.Test

/** 插件库：勾几个一起装、一起启用；卡片和列表；介绍里的配图。插件源是 run.py 的 `make_store`。 */
class StoreTest : Flow() {
    private fun library() {
        open()
        tap(Host.name(), 30)
        see("主机")
        tap(Host.name())
        // 在第一屏下面，页面出来了再翻
        see("主机地址")
        holds("翻到「插件」") { shows("插件") || run { scroll(down = true); false } }
        tap("插件")
        tap("插件库")
        see("blue", 30)
    }

    /** 装着的插件：名字 → 状态。 */
    private fun states(): Map<String, String> {
        val rows = JSONObject(Host.kuai("plugin", "list", "--json")).getJSONArray("plugins")
        return (0 until rows.length()).map { rows.getJSONObject(it) }.associate { it.getString("name") to it.getString("state") }
    }

    @Test
    fun 插件库_勾两个_一起装上启用() {
        library()
        hold("blue")
        see("已选 1 个插件")
        tap("green")
        see("已选 2 个插件")
        tap("安装并启用…")
        // 装好了才问，逐个列着
        see("启用 2 个插件？", 40)
        check(states().filterKeys { it in listOf("blue", "green") }.values.none { it == "enabled" }) { "没确认就启用了" }
        tap("启用")
        holds("两个都启用了", 40) { states().let { it["blue"] == "enabled" && it["green"] == "enabled" } }
        // 都做完了，不再勾选
        see("插件")
        gone("已选 2 个插件")
    }

    @Test
    fun 插件库_仅安装_在已安装里启用() {
        library()
        hold("plain")
        tap("仅安装")
        holds("装上了", 40) { "plain" in states() }
        see("插件")
        tap("已安装")
        tap("选择插件")
        tap("plain")
        tap("启用…")
        see("启用插件「plain」？")
        // 不确认就不启用，还勾着
        tap("取消")
        see("已选 1 个插件")
        check(states()["plain"] != "enabled")
        back()
        see("插件")
    }

    @Test
    fun 插件库_换成卡片_记得住_介绍里看大图() {
        library()
        tap("卡片")
        see("列表")
        tap("blue")
        see("blue 的第一张")
        tap("blue 的第一张")
        see("1 / 2")
        back()
        reads("blue 的说明")
        Host.stopApp()
        library()
        see("列表")
    }
}
