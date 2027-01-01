package io.github.finmoor.kuai.e2e

import androidx.test.uiautomator.By
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Test

/** 设置里的记忆、来源、技能：开记忆、两个项目共用一份，添加、移除来源，接管程序自己目录里的技能。 */
class AgentTest : Flow() {
    @After
    fun bare() = Host.bare()

    private fun settings(name: String) {
        open()
        see(Host.name(), 30)
        tap("设置")
        tap(name, 30)
    }

    /** 添加页右上角的「来源」（来源那一排也叫这个名字）。 */
    private fun toSources() = find(By.desc("来源").clickable(true), "来源").click()

    private fun shelf() = JSONObject(Host.kuai("api", "skills.list", "{}"))

    /** 由 Kuai 管理的技能里叫 `name` 的。 */
    private fun managed(name: String): JSONObject? =
        shelf().getJSONArray("skills").objects().map { it.getJSONObject("skill") }.firstOrNull { it.getString("name") == name }

    private fun JSONArray.objects() = (0 until length()).map { getJSONObject(it) }

    @Test
    fun 开启记忆_两个项目共用一份_再关掉() {
        Host.kuai("repo", "add", "shop")
        Host.kuai("repo", "add", "tools")
        fun state() = JSONObject(Host.kuai("api", "memory.list", "{}"))
        fun switch(on: Boolean) = Host.kuai("api", "memory.switch", JSONObject().put("on", on).toString())
        // 有内容的项目才列出来
        switch(true)
        val note = JSONObject().put("dir", Host.place("code/shop")).put("about", "提交说明用英文").put("text", "提交说明一律用英文。")
        Host.kuai("api", "memory.save", note.toString())
        switch(false)
        settings("记忆")
        tap("使用记忆", 30)
        see("使用记忆？")
        see("所有项目")
        tap("开启")
        gone("使用记忆？")
        holds("总开关开了") { state().getBoolean("on") }
        downTo("shop")
        tap("shop")
        see("提交说明用英文")
        tap("更多")
        tap("与其他项目共用…")
        see("与 shop 共用记忆")
        tap("tools")
        reads("与所选的 1 个项目合并")
        tap("保存")
        gone("与 shop 共用记忆")
        holds("共用着", 30) { state().getJSONArray("projects").objects().any { (it.optJSONArray("also")?.length() ?: 0) > 0 } }
        back()
        upTo("使用记忆")
        tap("使用记忆")
        see("关闭记忆？")
        tap("关闭")
        holds("总开关关了") { !state().getBoolean("on") }
        gone("使用范围")
    }

    @Test
    fun 添加来源_从里面添加技能_移除() {
        settings("技能")
        tap("添加技能", 30)
        see("添加技能")
        toSources()
        // 头一次要读内置的几个
        see("skills.sh", 60)
        tap("添加来源")
        type(Host.place("kit"))
        tap("添加")
        reads("2 个技能", 40)
        // 弹层还在收，这时返回只关了它
        gone("取消")
        back()
        see("添加技能")
        downTo("tidy-notes")
        tap("tidy-notes")
        tap("安装", 30)
        holds("加上了", 40) { managed("tidy-notes") != null }
        // 还在添加页，那一行变成「已安装」
        see("添加技能")
        see("已安装")
        toSources()
        reads("2 个技能", 40)
        tapPart("/kit")
        tap("移除…")
        reads("移除来源 ")
        tap("同时删除其中的 1 个技能")
        tap("移除")
        holds("来源没了", 30) { !mentions("/kit") }
        holds("技能也删了", 30) { managed("tidy-notes") == null }
    }

    @Test
    fun 接管程序自己的技能_留在原处() {
        Host.ownSkill("greet")
        settings("技能")
        downTo("greet")
        tap("greet")
        tap("由 Kuai 管理…")
        see("由 Kuai 管理 greet？")
        tap("留在原处")
        tap("由 Kuai 管理")
        gone("由 Kuai 管理 greet？", 30)
        val row = until("由 Kuai 管理着", 30) { managed("greet") }
        check(row.getJSONObject("from").has("stay")) { "没留在原处：$row" }
        check(Host.read("fake/config/skills/greet/SKILL.md").contains("greet 的正文")) { "原处的内容没了" }
        check(shelf().getJSONArray("own").objects().none { it.getString("name") == "greet" }) { "还列在各程序自有里" }
    }

    @Test
    fun 各程序自有的技能按主机列_选一台只看它_在那台上接管() {
        Host.ownSkill("near")
        Host.ownSkill("far", other = true)
        val server = Host.kuai("host", "add", "build", "ops@server", "-q").substringAfterLast('\n').trim()
        try {
            settings("技能")
            // 两台的都列着，一台一组
            downTo("far")
            upTo("near")
            tap("build")
            gone("near")
            downTo("far")
            tap("far")
            tap("由 Kuai 管理…")
            see("由 Kuai 管理 far？")
            tap("留在原处")
            tap("由 Kuai 管理")
            gone("由 Kuai 管理 far？", 30)
            holds("在那台上接管了", 30) {
                val there = JSONObject(Host.other("api", "skills.list", "{}"))
                there.getJSONArray("skills").objects().any { it.getJSONObject("skill").getString("name") == "far" }
            }
            check(managed("far") == null) { "这台上也有了" }
            // 列在上面，写明只有那台能用
            upTo("仅用于 build")
            tap("全部")
            downTo("near")
        } finally {
            Host.kuai("host", "delete", server, "--yes")
        }
    }
}
