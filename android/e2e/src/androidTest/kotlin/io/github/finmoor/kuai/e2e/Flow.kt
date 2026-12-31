package io.github.finmoor.kuai.e2e

import android.content.Intent
import android.graphics.Point
import android.os.SystemClock
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.uiautomator.By
import androidx.test.uiautomator.BySelector
import androidx.test.uiautomator.Configurator
import androidx.test.uiautomator.StaleObjectException
import androidx.test.uiautomator.UiDevice
import androidx.test.uiautomator.UiObject2
import org.junit.Before
import org.junit.Rule
import org.junit.rules.TestWatcher
import org.junit.runner.Description
import java.io.File
import java.util.regex.Pattern

const val KUAI = "io.github.finmoor.kuai"

/** 一条流程：每条开始前应用是刚装好、只连着测试电脑的样子。找元素只按人看得见的字、读屏念的名字。 */
abstract class Flow {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()
    protected val device: UiDevice = UiDevice.getInstance(instrumentation)

    /** 挂了的留截图和界面树；`-e shots all` 时过了的也留。 */
    @get:Rule
    val watch = object : TestWatcher() {
        override fun failed(e: Throwable, description: Description) = shot("挂-" + description.methodName)

        override fun succeeded(description: Description) {
            if (InstrumentationRegistry.getArguments().getString("shots") != null) shot(description.methodName)
        }
    }

    protected fun shot(name: String) {
        val dir = File(instrumentation.targetContext.getExternalFilesDir(null), "shots").apply { mkdirs() }
        device.takeScreenshot(File(dir, "$name.png"))
        runCatching { File(dir, "$name.xml").outputStream().use { device.dumpWindowHierarchy(it) } }
    }

    @Before
    fun fresh() {
        // 找不到时自己会再找（[until]）：不用每次先等界面静下来，转圈的时候静不下来
        Configurator.getInstance().waitForIdleTimeout = 200
        Host.fresh()
    }

    /** 打开 Kuai（在后台的回到前台）。 */
    protected fun open() {
        val context = instrumentation.targetContext
        val intent = context.packageManager.getLaunchIntentForPackage(KUAI) ?: error("没装 Kuai")
        context.startActivity(intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    }

    /** 回到桌面，应用在后台被系统结束，再打开。 */
    protected fun reopen() {
        val before = pid()
        device.pressHome()
        // 系统不会刚切走就结束它：没发出去的话停下 0.4 秒才写盘
        SystemClock.sleep(1000)
        Host.stopApp()
        open()
        holds("换了一个进程") { pid().let { it.isNotEmpty() && it != before } }
    }

    private fun pid() = device.executeShellCommand("pidof $KUAI").trim()

    /** 字、读屏的名字正好是 `name` 的。 */
    private fun exact(name: String) = Pattern.compile(Pattern.quote(name), Pattern.DOTALL)

    /** 有 `name` 这几个字的。 */
    private fun having(name: String) = Pattern.compile(".*" + Pattern.quote(name) + ".*", Pattern.DOTALL)

    private fun pick(pattern: Pattern): UiObject2? =
        device.findObject(By.text(pattern)) ?: device.findObject(By.desc(pattern))

    /** 机器慢时等几倍久（`run.py --slow`） */
    private val slow = InstrumentationRegistry.getArguments().getString("slow")?.toIntOrNull() ?: 1

    /** 等到 `find` 给出东西；等不到就说在等什么。 */
    protected fun <T : Any> until(what: String, secs: Int = 15, find: () -> T?): T {
        val end = SystemClock.uptimeMillis() + secs * 1000 * slow
        while (true) {
            try {
                find()?.let { return it }
            } catch (_: StaleObjectException) {
                // 刚重画过，再找
            }
            if (SystemClock.uptimeMillis() > end) throw AssertionError("等了 ${secs * slow} 秒还没有：$what")
            SystemClock.sleep(80)
        }
    }

    protected fun holds(what: String, secs: Int = 15, ready: () -> Boolean) {
        until(what, secs) { if (ready()) true else null }
    }

    /** 看得到正好写着（叫）`name` 的。 */
    protected fun see(name: String, secs: Int = 15): UiObject2 = until(name, secs) { pick(exact(name)) }

    /** 看得到有这几个字的。 */
    protected fun reads(part: String, secs: Int = 15): UiObject2 = until("…$part…", secs) { pick(having(part)) }

    protected fun shows(name: String): Boolean = pick(exact(name)) != null

    protected fun mentions(part: String): Boolean = pick(having(part)) != null

    protected fun gone(name: String, secs: Int = 15) = holds("「$name」不见了", secs) { !shows(name) }

    protected fun tap(name: String, secs: Int = 15) = press(name, secs) { it.click() }

    protected fun tapPart(part: String, secs: Int = 15) {
        until("…$part…", secs) { pick(having(part))?.also { it.click() } }
    }

    /** 往上翻，翻到看得见正好写着 `name` 的。 */
    protected fun upTo(name: String) {
        holds("往上翻到「$name」", 30) { shows(name).also { if (!it) scroll(down = false) } }
        still(name)
    }

    /** 往下翻，翻到看得见正好写着 `name` 的。 */
    protected fun downTo(name: String) {
        holds("往下翻到「$name」", 30) { shows(name).also { if (!it) scroll(down = true) } }
        still(name)
    }

    /** 列表还在滑、键盘还在升起时它跟着挪，点下去会落空：等它不动了。 */
    private fun still(name: String) {
        var last = see(name).visibleBounds
        holds("「$name」不挪了") {
            SystemClock.sleep(300)
            see(name).visibleBounds.let { now -> (now == last).also { last = now } }
        }
    }

    protected fun hold(name: String, secs: Int = 15) = press(name, secs) { it.longClick() }

    private fun press(name: String, secs: Int, act: (UiObject2) -> Unit) {
        until(name, secs) { pick(exact(name))?.also(act) }
    }

    protected fun find(selector: BySelector, what: String, secs: Int = 15): UiObject2 = until(what, secs) { device.findObject(selector) }

    /** 输入框：页面上唯一的那个（有几个的先点中一个）。 */
    protected fun box(): UiObject2 = until("输入框") {
        val all = device.findObjects(By.clazz("android.widget.EditText"))
        all.firstOrNull { it.isFocused } ?: all.lastOrNull()
    }

    protected fun type(text: String) {
        // 还没连上时输入框是禁用的，写不进去
        holds("输入框能用了", 40) { box().isEnabled }
        box().click()
        holds("输入框里是「$text」") { box().text == text || run { box().text = text; false } }
    }

    protected fun send() {
        still("发送")
        tap("发送")
    }

    protected fun back() {
        device.pressBack()
    }

    /** 往上翻一屏、往下翻一屏。 */
    protected fun scroll(down: Boolean) {
        val (w, h) = Point(device.displayWidth, device.displayHeight).let { it.x to it.y }
        val (from, to) = if (down) h * 3 / 4 to h / 3 else h / 3 to h * 3 / 4
        device.swipe(w / 2, from, w / 2, to, 20)
    }
}
