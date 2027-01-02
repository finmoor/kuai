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

    /** 仓库里嵌着另一个仓库，AI 干活时 `cd` 了进去：那里是另一个项目，空的。写的记忆、「详情」里的目录和记了几条还是原来的。 */
    @Test
    fun 进了嵌着的仓库_写的记忆照样点得开() {
        Host.kuai("repo", "add", "shop")
        Host.kuai("api", "memory.switch", JSONObject().put("on", true).toString())
        remember("code/shop", "压测用 64 个协程", "压测用 64 个协程。")
        Host.write("code/shop/nested/.git/config", "")
        val term = Host.chat("你好", "嵌着的")
        open()
        see(Host.name(), 30)
        tap("嵌着的", 30)
        see("收到：你好", 30)
        val book = JSONObject(Host.kuai("api", "memory.book", JSONObject().put("dir", Host.place("code/shop")).toString()))
        val own = ".kuai" + book.getString("files").replace('\\', '/').substringAfter("/.kuai").removeSuffix("/notes") + "/claude/tag-first.md"
        Host.write("home/$own", "---\nname: tag-first\ndescription: 发版先打标签\nmetadata:\n  type: project\n---\n\n先打标签。\n")
        Host.enter(term, "cd ${Host.place("code/shop/nested")} touch ${Host.place("home/$own")}")
        tap("tag-first", 30)
        see("先打标签。", 30)
        back()
        back()
        tap("详情")
        reads("shop", 30)
        gone("nested")
        tap("记忆")
        see("压测用 64 个协程", 30)
        see("发版先打标签")
        back()
        back()
        // 已经删掉的说一声，不打开别的
        val gone = JSONObject().put("key", book.getJSONObject("place").getString("key")).put("names", JSONArray().put("tag-first")).put("act", "remove")
        Host.kuai("api", "memory.change", gone.toString())
        tap("tag-first")
        see("没有这条记忆", 30)
        see("收到：你好")
    }

    @Test
    fun 整理记忆_看得到做到哪_回去照样做_做完换成结果() {
        Host.kuai("preset", "set", "替身整理", "--hosts", "all")
        Host.kuai("oneshot", "set", "替身整理")
        try {
            tidying()
        } finally {
            Host.kuai("oneshot", "clear")
            Host.kuai("preset", "set", "替身整理", "--hosts", "none")
        }
    }

    private fun tidying() {
        Host.kuai("repo", "add", "shop")
        Host.kuai("api", "memory.switch", JSONObject().put("on", true).toString())
        fun save(about: String): String {
            val note = JSONObject().put("dir", Host.place("code/shop")).put("about", about).put("text", "$about。").put("kind", "project")
            return JSONObject(Host.kuai("api", "memory.save", note.toString())).getString("name")
        }
        val edit = JSONObject().put("op", "edit").put("name", save("发版前先测")).put("type", "project")
            .put("description", "发版前跑一遍全部测试").put("text", "发版前跑一遍全部测试。").put("why", "写得更清楚")
        val archive = JSONObject().put("op", "archive").put("name", save("2.0 的迁移")).put("why", "已完成")
        val answer = JSONArray().put(edit).put(archive).toString()
        fun tidier(key: String, text: String) = Host.write("fake/tidy.json", JSONObject().put(key, text).toString())
        tidier("part", answer.substringBefore("},{") + "},{")
        settings("记忆")
        downTo("shop")
        tap("shop")
        tap("更多")
        tap("整理…")
        reads("精简现有的 ")
        tap("开始整理")
        see("正在整理 shop", 30)
        reads(" 条记忆")
        reads("正在写第 2 处", 30)
        see("发版前跑一遍全部测试")
        shot("整理记忆-进度")
        back()
        reads("正在写第 2 处")
        shot("整理记忆-项目页")
        tap("正在整理… 1/1")
        see("取消整理")
        tidier("answer", answer)
        see("整理结果", 30)
        see("全部撤销")
        gone("取消整理")
        shot("整理记忆-结果")
        back()
        gone("2.0 的迁移")
        // 取消的马上停，什么都没改：那一页跟着关掉
        tidier("part", "[{")
        tap("更多")
        tap("整理…")
        tap("开始整理")
        reads("正在写第 1 处", 30)
        tap("取消整理")
        gone("取消整理", 30)
        see("发版前跑一遍全部测试")
    }

    /** `dir` 里记一条；[other]：在另一台主机上。 */
    private fun remember(dir: String, about: String, text: String, other: Boolean = false) {
        val note = JSONObject().put("dir", Host.place(dir)).put("about", about).put("text", text).toString()
        if (other) Host.other("api", "memory.save", note) else Host.kuai("api", "memory.save", note)
    }

    /** `wiki` 那一份里说明是 `about` 的，用于哪台（空着是所有主机）；`other`：在另一台主机上看。 */
    private fun only(about: String, other: Boolean = false): String? {
        fun ask(method: String, what: JSONObject) =
            JSONObject(if (other) Host.other("api", method, what.toString()) else Host.kuai("api", method, what.toString()))
        val one = ask("memory.list", JSONObject()).getJSONArray("projects").objects().firstOrNull { it.getString("name") == "wiki" } ?: return null
        return ask("memory.book", JSONObject().put("key", one.getString("key"))).getJSONArray("items").objects()
            .firstOrNull { it.getString("about") == about }?.optString("only")
    }

    @Test
    fun 两台共用的记忆_改成仅用于一台_那台离线也改得了() {
        Host.kuai("repo", "add", "shop")
        Host.kuai("repo", "add", "wiki")
        Host.other("repo", "add", "wiki")
        val server = Host.kuai("host", "add", "study", "ops@server", "-q").substringAfterLast('\n').trim()
        try {
            Host.kuai("api", "memory.switch", JSONObject().put("on", true).toString())
            holds("那台也开了", 30) { JSONObject(Host.other("api", "memory.list", "{}")).getBoolean("on") }
            remember("code/shop", "提交说明用英文", "提交说明一律用英文。")
            remember("code/wiki", "测试前先建索引", "测试前先建索引，否则要跑十分钟。", other = true)
            holds("那台写的到了", 30) { only("测试前先建索引") == "" }
            settings("记忆")
            see("study", 30)
            downTo("shop")
            // 只看那台的
            upTo("study")
            tap("study")
            gone("shop")
            downTo("wiki")
            tap("wiki")
            tap("测试前先建索引")
            tap("适用主机", 30)
            tap("仅 study")
            holds("只用于那台了") { only("测试前先建索引").orEmpty().isNotEmpty() }
            holds("那台也知道了", 30) { only("测试前先建索引", other = true).orEmpty().isNotEmpty() }
            shot("仅用于一台")
            Host.study(up = false)
            tap("适用主机")
            tap("所有主机")
            holds("离线也改了") { only("测试前先建索引") == "" }
            back()
            reads("未连接", 40)
            shot("那台离线")
            Host.study(up = true)
            holds("那台上线后跟着改了", 60) { only("测试前先建索引", other = true) == "" }
        } finally {
            Host.study(up = true)
            Host.kuai("host", "delete", server, "--yes")
            Host.other("repo", "remove", "wiki", "--yes")
        }
    }

    @Test
    fun 服务在各台主机上怎样_一台一行_离线的写未连接() {
        // 谁也连不上的地址：各台都写无法连接
        Host.kuai("mcp", "add", "--name", "docs", "http://127.0.0.1:9/mcp")
        val server = Host.kuai("host", "add", "study", "ops@server", "-q").substringAfterLast('\n').trim()
        fun there() = JSONObject(Host.other("api", "mcp.list", "{}")).getJSONArray("servers").objects()
        try {
            holds("那台也有了", 30) { there().isNotEmpty() }
            settings("MCP")
            downTo("docs")
            tap("docs")
            // 打开就检查，那台也检查
            downTo("study")
            holds("那台检查过了", 40) { there().first().has("checked") }
            reads("无法连接", 30)
            see("重试", 30)
            shot("服务在各台主机上")
            Host.study(up = false)
            reads("未连接", 40)
            shot("一台离线")
        } finally {
            Host.study(up = true)
            Host.kuai("host", "delete", server, "--yes")
            Host.kuai("mcp", "remove", "docs", "--yes")
        }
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
        val server = Host.kuai("host", "add", "study", "ops@server", "-q").substringAfterLast('\n').trim()
        try {
            settings("技能")
            // 两台的都列着，一台一组
            downTo("far")
            upTo("near")
            tap("study")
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
            upTo("仅用于 study")
            tap("全部")
            downTo("near")
        } finally {
            Host.kuai("host", "delete", server, "--yes")
        }
    }
}
