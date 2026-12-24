package io.github.finmoor.kuai.ui

import android.content.Context
import android.graphics.Bitmap
import androidx.annotation.DrawableRes
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.Clipboard
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import io.github.finmoor.kuai.Kuai
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.SessionShow
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.JobView
import io.github.finmoor.kuai.core.WorkDone
import io.github.finmoor.kuai.core.WorkInsert
import io.github.finmoor.kuai.core.WorkOpen
import io.github.finmoor.kuai.core.offerIcon
import io.github.finmoor.kuai.core.svgMask
import io.github.finmoor.kuai.front.SessionRow
import io.github.finmoor.kuai.front.ViewProgress
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

// 叫插件做一件事：做得久的在上面出一张卡片（写做到哪了、能取消），做完照它回的提示、复制、打开网址、跳过去。

/**
 * 一条提示，挂在应用上（[Kuai.note]）：离开了原来那一页、换了主机照样看得到。[host] 是哪台主机上的，不是正看着的那台
 * 时写出来。[follow] 是点「打开」接着办的；[copy] 是能复制走的字。
 */
internal class DeskNote(
    val host: String,
    val title: String,
    val text: String = "",
    val bad: Boolean = false,
    val follow: Follow? = null,
    val copy: String = "",
)

/** 提示上点了「打开」要办的：到主机 [host] 上去做。 */
internal sealed class Follow(val host: String) {
    /** 打开会话 [id] */
    class Session(host: String, val id: String) : Follow(host)

    /** 回到新建会话页 */
    class New(host: String) : Follow(host)

    /** 照插件回的接着办，[name] 是做了什么 */
    class Work(host: String, val name: String, val rest: WorkDone) : Follow(host)
}

/** 提示的标题：菜单、按钮上表示还要填的「…」不带。 */
private fun titled(name: String) = name.removeSuffix("…")

/** 改对话输入框里的草稿：开着的直接改，没开着的先记着，打开时再改。键是「主机/会话」。只在主线程上用。 */
internal object ChatDrafts {
    private val open = HashMap<String, ((String) -> String) -> Unit>()
    private val waiting = HashMap<String, (String) -> String>()

    /** 在后面接一段，中间空一行（同电脑版）。 */
    fun append(key: String, text: String) = change(key) { if (it.isBlank()) text else it.trimEnd() + "\n\n" + text }

    /** 没发出去的退回来：之后又写了的排在它后面。 */
    fun restore(key: String, text: String) = change(key) { now -> listOf(text, now).filter { it.isNotBlank() }.joinToString("\n") }

    fun attach(key: String, edit: ((String) -> String) -> Unit) {
        open[key] = edit
        waiting.remove(key)?.let(edit)
    }

    fun detach(key: String, edit: ((String) -> String) -> Unit) {
        if (open[key] === edit) open.remove(key)
    }

    private fun change(key: String, change: (String) -> String) {
        open[key]?.let { return it(change) }
        val before = waiting[key]
        waiting[key] = if (before == null) change else ({ change(before(it)) })
    }
}

/**
 * 插件做完以后要办的都经它，一台主机一份（[LocalDesk]）：离开了原来那一页也照办。要跳过去的几样由 App 给。
 */
@Stable
internal class PluginDesk(
    val core: Core,
    val host: String,
    hostName: String,
    private val clipboard: Clipboard,
    val scope: CoroutineScope,
    private val context: Context,
) {
    /** 打开主机上的文件、本机网址：叠在最上面 */
    val nav = FileNav(core, host, hostName, "", scope, context).also { it.desk = this }
    private val app = context.applicationContext as Kuai

    /** 盖着主界面、自己画着 [DeskLayer] 的弹层有几个 */
    var covers by mutableIntStateOf(0)

    /** 正看着这台主机。换到别的主机去了的，做完只提示 */
    var here = false

    /** 正看着哪个会话，显示的是不是对话 */
    var looking: Pair<String, Boolean>? = null

    /** 列表里的会话；没有的是结束了 */
    var find: (String) -> SessionRow? = { null }
    var toSession: (String) -> Unit = {}
    var toPage: (String) -> Unit = {}

    fun say(title: String, text: String = "", bad: Boolean = false) {
        app.note.value = DeskNote(host, title, text, bad)
    }

    fun fail(name: String, reason: String) = say(context.getString(R.string.work_failed, titled(name)), reason, bad = true)

    /** 做 `name`：做完照它回的办，没做成的写原因。`before`：办之前先做的；`onLeave` 见 [settle]。 */
    fun run(name: String, onLeave: () -> Unit = {}, before: () -> Unit = {}, block: () -> WorkDone?): Job = scope.launch {
        call(block).fold({
            if (it != null) {
                before()
                settle(name, it, onLeave)
            }
        }, { fail(name, it.reason()) })
    }

    /**
     * 照插件回的办：`name` 是做了什么（提示的标题）。表单各格的原因由表单自己写。插了字的调 `onLeave`。已经在看别的
     * 主机的，要跳过去的、插字的先不办，提示上点「打开」再办。
     */
    suspend fun settle(name: String, done: WorkDone, onLeave: () -> Unit = {}) {
        if (done.copy.isNotEmpty()) clipboard.put(done.copy)
        if (!here && (done.insert != null || done.open != null || done.url.isNotEmpty())) {
            val rest = done.copy(note = "", copy = "")
            app.note.value = DeskNote(host, titled(name), done.note, follow = Follow.Work(host, name, rest))
            return
        }
        if (done.note.isNotEmpty()) say(titled(name), done.note)
        done.insert?.let { insert(it, stay = done.open != null) }
        when (val open = done.open) {
            is WorkOpen.Session -> openSession(open.session)
            is WorkOpen.File -> nav.openText(open.path)
            is WorkOpen.Page -> toPage(open.key)
            null -> {}
        }
        if (done.url.isNotEmpty()) {
            if (done.local) nav.push(FilePage.Web(done.url)) else openUrl(context, done.url)
        }
        if (done.insert != null) onLeave()
    }

    fun openSession(id: String) {
        if (find(id) == null) say(context.getString(R.string.chat_ended)) else toSession(id)
    }

    /** 插进会话的输入框：看的是对话的接在草稿后面，别的由主机插进终端。不在眼前的先切过去（插件另说了去哪的不切）。 */
    private suspend fun insert(into: WorkInsert, stay: Boolean) {
        val row = find(into.session)
        val here = looking?.takeIf { it.first == into.session }
        val show = app.sessionShow.value
        val talk = here?.second ?: (row?.talk == true && (row.chatFirst || show == SessionShow.CHAT))
        if (row != null && here == null && !stay) toSession(into.session)
        if (talk) {
            ChatDrafts.append("$host/${into.session}", into.text)
        } else {
            call { core.insertText(host, into.session, into.text) }.onFailure { say(it.reason(), bad = true) }
        }
    }
}

internal val LocalDesk = staticCompositionLocalOf<PluginDesk?> { null }

/** 主机 `host` 上的那一份；要跳过去的几样每次重画时换成新的。 */
@Composable
internal fun rememberDesk(
    core: Core,
    host: String,
    hostName: String,
    find: (String) -> SessionRow?,
    toSession: (String) -> Unit,
    toPage: (String) -> Unit,
): PluginDesk {
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    val desk = remember(core, host) { PluginDesk(core, host, hostName, clipboard, scope, context) }
    SideEffect {
        desk.find = find
        desk.toSession = toSession
        desk.toPage = toPage
    }
    DisposableEffect(desk) {
        desk.here = true
        onDispose { desk.here = false }
    }
    return desk
}

/** 正在做的几件和提示：在顶上，不挡底下的按钮和输入框。弹层是单独的窗口，盖住主界面的，在里面另放一份。 */
@Composable
internal fun DeskLayer(desk: PluginDesk, modifier: Modifier = Modifier) {
    val app = LocalContext.current.applicationContext as Kuai
    val jobs by app.board.jobs.collectAsState()
    val shown by app.note.collectAsState()
    val locked by app.locked.collectAsState()
    val hosts by app.board.hosts.collectAsState()
    val open by app.shown.collectAsState()
    val note = shown
    val owner = LocalLifecycleOwner.current
    // 在后台、锁着时看不到，不算时间
    LaunchedEffect(note, locked, owner) {
        if (note != null && !locked) {
            owner.repeatOnLifecycle(Lifecycle.State.RESUMED) {
                // 要看原因、能点的多留一会儿
                delay(if (note.bad || note.follow != null) 12_000 else 6000)
                app.note.compareAndSet(note, null)
            }
        }
    }
    if (jobs.isEmpty() && note == null) return
    Column(
        modifier.wide().padding(horizontal = 12.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        jobs.forEach { JobCard(it) { desk.core.cancelJob(it.id) } }
        if (note != null) {
            val where = if (note.host == desk.host) "" else hosts.orEmpty().firstOrNull { it.id == note.host }?.name.orEmpty()
            // 正看着那个会话的不用「打开」
            val follow = note.follow?.takeIf { it !is Follow.Session || open != it.host to it.id }
            NoteCard(note, where, onOpen = follow?.let { { app.follow.value = it } }) { app.note.value = null }
        }
    }
}

@Composable
private fun DeskCard(content: @Composable () -> Unit) {
    val p = kuai
    val shape = RoundedCornerShape(16.dp)
    Box(
        Modifier.fillMaxWidth().shadow(10.dp, shape).clip(shape).background(p.raised).border(1.dp, p.line, shape),
    ) { content() }
}

@Composable
private fun JobCard(job: JobView, onCancel: () -> Unit) {
    val p = kuai
    DeskCard {
        Column(Modifier.padding(start = 16.dp, end = 6.dp, bottom = 14.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        job.name,
                        color = p.fg,
                        fontSize = 15.sp,
                        fontWeight = FontWeight.SemiBold,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                    Text(job.plugin, color = p.mute, fontSize = 13.sp, maxLines = 1)
                }
                TextLink(stringResource(R.string.cancel), onCancel)
            }
            Box(Modifier.padding(end = 10.dp)) { ProgressLine(job.progress) }
        }
    }
}

@Composable
private fun NoteCard(note: DeskNote, where: String, onOpen: (() -> Unit)?, onClose: () -> Unit) {
    val p = kuai
    val close = stringResource(R.string.close)
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    DeskCard {
        Row(Modifier.padding(start = 14.dp, end = 2.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Ico(
                if (note.bad) R.drawable.ic_triangle_alert else R.drawable.ic_info,
                if (note.bad) p.red else p.accText,
                size = 18.dp,
                modifier = Modifier.padding(top = 13.dp).size(18.dp),
            )
            Column(
                Modifier.weight(1f).heightIn(max = 220.dp).verticalScroll(rememberScrollState()).padding(vertical = 12.dp),
            ) {
                Text(note.title, color = p.fg, fontSize = 15.sp, lineHeight = 20.sp, fontWeight = FontWeight.SemiBold)
                if (note.text.isNotEmpty()) {
                    Text(note.text, color = p.mute, fontSize = 13.5.sp, lineHeight = 20.sp, modifier = Modifier.padding(top = 2.dp))
                }
                if (where.isNotEmpty()) Text(where, color = p.dim, fontSize = 12.5.sp, modifier = Modifier.padding(top = 2.dp))
                if (onOpen != null || note.copy.isNotEmpty()) {
                    // 文字自己有 10 的左边距：和上面对齐
                    Row(Modifier.offset(x = (-10).dp)) {
                        if (onOpen != null) {
                            TextLink(stringResource(R.string.open)) {
                                onOpen()
                                onClose()
                            }
                        }
                        if (note.copy.isNotEmpty()) {
                            TextLink(stringResource(R.string.copy)) {
                                scope.launch { clipboard.put(note.copy) }
                                onClose()
                            }
                        }
                    }
                }
            }
            Box(
                Modifier.size(44.dp).clip(CircleShape).clickable(onClick = onClose).semantics { contentDescription = close },
                contentAlignment = Alignment.Center,
            ) { Ico(R.drawable.ic_x, p.mute, size = 17.dp) }
        }
    }
}

/** 主色的文字按钮：放在一行字里。 */
@Composable
internal fun TextLink(text: String, onClick: () -> Unit) {
    Text(
        text,
        color = kuai.accText,
        fontSize = 14.sp,
        fontWeight = FontWeight.Medium,
        maxLines = 1,
        modifier = Modifier.clip(RoundedCornerShape(8.dp)).clickable(onClick = onClick).padding(horizontal = 10.dp, vertical = 11.dp),
    )
}

/** 做到哪了：左边写在做什么，右边写几分之几，下面是条；不知道一共多少的只转。 */
@Composable
internal fun ProgressLine(progress: ViewProgress) {
    val p = kuai
    Column {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            if (progress.percent == null) Spinner(14.dp)
            Text(progress.text, color = p.mute, fontSize = 13.5.sp, lineHeight = 19.sp, modifier = Modifier.weight(1f))
            if (progress.count.isNotEmpty()) Text(progress.count, color = p.mute, fontSize = 13.sp)
        }
        progress.percent?.let { percent ->
            Spacer(Modifier.height(8.dp))
            Box(Modifier.fillMaxWidth().height(5.dp).clip(CircleShape).background(p.high)) {
                Box(Modifier.fillMaxWidth(percent / 100f).height(5.dp).clip(CircleShape).background(p.accFill))
            }
        }
    }
}

// ---------------- 图标 ----------------

/** 画过的图标：同一份 SVG 在同一个大小只画一次 */
private val masks = HashMap<Pair<String, Int>, ImageBitmap?>()

private fun maskOf(svg: String, px: Int): ImageBitmap? = masks.getOrPut(svg to px) {
    val alpha = svgMask(svg, px.toUInt()) ?: return@getOrPut null
    val pixels = IntArray(px * px) { (alpha[it].toInt() and 0xff shl 24) or 0xffffff }
    Bitmap.createBitmap(pixels, px, px, Bitmap.Config.ARGB_8888).asImageBitmap()
}

/** 没给图标的 `kind`（`page`、`panel`、`command`…）画哪个。 */
@DrawableRes
internal fun offerDrawable(kind: String): Int = PLUGIN_ICONS[offerIcon(kind)] ?: R.drawable.ic_package

/** 插件自己的图标：单色的 SVG，当遮罩照 `tint` 上色。没给的、读不懂的画 `kind` 通用的。 */
@Composable
internal fun PluginIcon(svg: String, kind: String, tint: Color, size: Dp = 20.dp) {
    val px = with(LocalDensity.current) { size.roundToPx() }
    val mask = remember(svg, px) { if (svg.isEmpty()) null else maskOf(svg, px) }
    if (mask != null) Icon(mask, contentDescription = null, tint = tint, modifier = Modifier.size(size)) else Ico(offerDrawable(kind), tint, size)
}

/** 图标牌：圆角的底上一个图标。 */
@Composable
internal fun IconTile(size: Dp = 40.dp, icon: @Composable (Color) -> Unit) {
    val p = kuai
    Box(
        Modifier.size(size).background(p.high, RoundedCornerShape(size * 0.3f)),
        contentAlignment = Alignment.Center,
    ) { icon(p.mute) }
}
