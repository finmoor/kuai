package io.github.finmoor.kuai.e2e

import org.junit.After
import org.junit.Test

/** 时区：电脑当成在洛杉矶（run.py 的 `FR_KUAID_ZONE`），手机上选别的。 */
class ZoneTest : Flow() {
    private var task = ""

    @After
    fun clean() {
        if (task.isNotEmpty()) Host.kuai("task", "delete", task, "--yes")
    }

    private fun pick(city: String, name: String) {
        tapPart("界面中的时间按此时区显示")
        type(city)
        // 搜索框里也写着城市名，点下面那一行
        tapPart(name)
        gone("搜索城市或 UTC 偏移")
    }

    @Test
    fun 选了时区_任务照它写_附上电脑的() {
        task = Host.kuai("task", "add", "-q", "--name", "每天看看", "--job", "command git --version", "--schedule", "daily 09:00", "--tz", "America/Los_Angeles", "--enabled", "yes")
        open()
        tap("设置")
        // 东京不用夏令时，洛杉矶用：比它早 16 或 17 小时
        pick("东京", "Asia/Tokyo")
        reads("东京 UTC+9")
        back()
        tap("任务")
        tap("每天看看")
        holds("任务的时间照东京写") { mentions("每天 01:00") || mentions("每天 02:00") }
        reads("主机 前一天 09:00")
        reads("按主机时区")
    }
}
