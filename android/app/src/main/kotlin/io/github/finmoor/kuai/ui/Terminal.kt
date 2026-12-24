package io.github.finmoor.kuai.ui

import android.graphics.Paint
import android.graphics.Typeface
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.annotation.DrawableRes
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.TextAutoSize
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.Kuai
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.HostStatus
import io.github.finmoor.kuai.core.Screen
import io.github.finmoor.kuai.core.SendFile
import io.github.finmoor.kuai.core.SendListener
import io.github.finmoor.kuai.core.SendSource
import io.github.finmoor.kuai.core.TermHandle
import io.github.finmoor.kuai.core.TermLink
import io.github.finmoor.kuai.core.TermKey
import io.github.finmoor.kuai.core.TermListener
import io.github.finmoor.kuai.core.TermPhase
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.flow.MutableStateFlow
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.math.floor

/** 核心推来的画面和连接状态（在 Rust 的线程上写）。 */
private class TermFeed : TermListener {
    val screen = MutableStateFlow<Screen?>(null)
    val phase = MutableStateFlow<TermPhase>(TermPhase.Connecting)

    override fun screenChanged(screen: Screen) {
        this.screen.value = screen
    }

    override fun phaseChanged(phase: TermPhase) {
        this.phase.value = phase
    }
}

/** 按键栏的一个键：标签（空的画回车图标）、读屏念的名字、发的键、占的宽度（按标签长短分）。 */
private class Key(val label: String, val name: String, val key: TermKey, val weight: Float)

private val KEYS = listOf(
    Key("Esc", "Esc", TermKey.ESCAPE, 0.9f),
    Key("Tab", "Tab", TermKey.TAB, 0.9f),
    Key("⇧Tab", "Shift+Tab", TermKey.BACK_TAB, 1.1f),
    Key("Ctrl+C", "Ctrl+C", TermKey.CTRL_C, 1.5f),
    // 左右两个：选模型时调思考深度（Antigravity CLI）、在选项卡之间换，只能用它们
    Key("←", "Left", TermKey.LEFT, 0.8f),
    Key("↑", "Up", TermKey.UP, 0.8f),
    Key("↓", "Down", TermKey.DOWN, 0.8f),
    Key("→", "Right", TermKey.RIGHT, 0.8f),
    Key("", "Enter", TermKey.ENTER, 0.9f),
)

/** 从终端外面往里送命令（SSH 终端的快捷命令）：终端打开着时挂着它的句柄。 */
class TermControl {
    internal var handle: TermHandle? = null

    fun sendLine(text: String) {
        handle?.sendLine(text)
    }
}

/** 一次最多选这么多张图片发给终端 */
private const val SEND_IMAGES_MAX = 9

/** 正在往终端里发的那一批：传到第几个（从 0 起）、它的名字、传了多少。`name` 为空是还在准备。 */
private class Sending(val name: String, val index: Int, val count: Int, val sent: Long, val total: Long)

/** 一个终端会话：画面、按键栏、输入框。离开时算看过。`onReconnect`：SSH 终端没连上、断了时提示条上的
 * 「重新连接」。`files`：能不能往里发图片、文件（传到会话所在的主机，贴路径）；SSH 终端里的程序在另一台
 * 机器上，读不到那个路径，不给发。`chat`：这个会话选的是看对话（休眠着时照它盖不盖程序存的对话）。 */
@Composable
fun TerminalBody(
    core: Core,
    host: String,
    id: String,
    control: TermControl? = null,
    files: Boolean = true,
    onReconnect: (() -> Unit)? = null,
    chat: Boolean = false,
) {
    val feed = remember(host, id) { TermFeed() }
    val handle = remember(host, id) { core.openTerm(host, id, feed) }
    DisposableEffect(handle) {
        control?.handle = handle
        onDispose {
            if (control?.handle === handle) control.handle = null
            handle.close()
            core.see(host, id)
        }
    }
    TermView(handle, feed, draftKey = "$host/$id", files, onReconnect, chat) {
        ChatBody(core, host, id, tool = null, asleep = true)
    }
}

/** 定时任务一次运行结束时存下的最后画面：只看，没有按键栏和输入框。 */
@Composable
fun RunScreenBody(core: Core, host: String, run: String) {
    StillBody(host, run) { feed -> core.openRunScreen(host, run, feed) }
}

/** 终端归档存下的画面：只看，能往回翻。`transcript`：盖上程序自己存的对话（选的是看对话；全屏的 AI 程序
 * 存下的只有最后一屏，也盖。读到了才画，`archive:` 加编号同 `fr_core::protocol::ARCHIVE_TERM`）。 */
@Composable
fun ArchiveScreenBody(core: Core, host: String, archive: String, transcript: Boolean) {
    val cover: (@Composable () -> Unit)? = if (transcript) {
        { ChatBody(core, host, "archive:$archive", tool = null, asleep = true) }
    } else {
        null
    }
    StillBody(host, archive, cover) { feed -> core.openArchiveScreen(host, archive, feed) }
}

/** 只看的一屏（`key` 是哪一屏）：在后台取来，取不到写原因。`cover` 盖在画面上（见 [TermView]）。 */
@Composable
private fun StillBody(host: String, key: String, cover: (@Composable () -> Unit)? = null, open: (TermFeed) -> TermHandle) {
    val feed = remember(host, key) { TermFeed() }
    var handle by remember(host, key) { mutableStateOf<TermHandle?>(null) }
    var error by remember(host, key) { mutableStateOf<String?>(null) }
    // 没取到的，重新连上以后再取
    val hosts by (LocalContext.current.applicationContext as Kuai).board.hosts.collectAsState()
    val live = hosts.orEmpty().any { it.id == host && it.status is HostStatus.Connected }
    LaunchedEffect(host, key, live) {
        if (handle != null || error != null && !live) return@LaunchedEffect
        error = null
        withContext(Dispatchers.IO) { runCatching { open(feed) } }
            .fold({ handle = it }, { error = it.reason() })
    }
    val shown = handle
    // 关的是这一轮拿到的那个：handle 从空变成打开的那一下，旧一轮的清理不能去关新的
    DisposableEffect(shown) { onDispose { shown?.close() } }
    val failed = error
    when {
        shown != null -> TermView(shown, feed, draftKey = null, transcript = cover)
        failed != null -> Empty(R.drawable.ic_cloud_off, failed)
        else -> Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { Spinner(22.dp) }
    }
}

/** 终端画面加按键栏、输入框。`draftKey` 为空是只看的画面：不显示按键栏、输入框和阶段的提示条。 */
@Composable
private fun TermView(
    handle: TermHandle,
    feed: TermFeed,
    draftKey: String?,
    files: Boolean = false,
    onReconnect: (() -> Unit)? = null,
    // 这个会话选的是看对话：休眠着时盖上对话。全屏的 AI 程序只存下最后一屏、往回翻不了，没选也盖
    chat: Boolean = false,
    // 休眠着、归档的，要显示里面那个 AI 程序存的对话时盖在画面上的对话
    transcript: (@Composable () -> Unit)? = null,
) {
    val p = kuai
    val context = LocalContext.current
    val app = context.applicationContext as Kuai
    val readOnly = draftKey == null
    LaunchedEffect(handle, p.dark) { handle.setDark(p.dark) }
    val screen by feed.screen.collectAsState()
    val phase by feed.phase.collectAsState()
    var draft by rememberSaveable(draftKey) { mutableStateOf("") }
    val focus = remember { FocusRequester() }
    val slept = screen?.slept
    val live = phase is TermPhase.Live && slept?.waking != true
    KeepAwake(!readOnly && phase is TermPhase.Live && slept == null)
    HideStatusBar()
    val land = isLandscape()
    // 手机上一行放得下几列：存下的画面比它宽时提示可横向滑动
    var fit by remember { mutableIntStateOf(0) }
    // 长按的路径、网址（会话页中才有）
    val nav = LocalFileNav.current
    val haptic = LocalHapticFeedback.current
    var pressed by remember(handle) { mutableStateOf<TermLink?>(null) }

    // 往终端里发图片、文件：准备、传到主机、贴路径都在后台做，这里只显示进度和没发成的原因
    val scope = rememberCoroutineScope()
    val progress = remember(handle) { MutableStateFlow<Sending?>(null) }
    val sending by progress.collectAsState()
    // 点了取消、离开了这一页：还在准备的那一批不再交给核心
    val stopped = remember(handle) { AtomicBoolean(false) }
    var notice by remember(handle) { mutableStateOf<String?>(null) }
    var choosing by remember { mutableStateOf(false) }
    val unreadable = stringResource(R.string.send_unreadable)
    val unreadableSome = stringResource(R.string.send_unreadable_some)
    val asleep = stringResource(R.string.send_asleep)
    val sendPicked = { uris: List<Uri>, images: Boolean ->
        if (uris.isNotEmpty() && progress.value == null) {
            notice = null
            stopped.set(false)
            progress.value = Sending("", 0, uris.size, 0, 0)
            scope.launch {
                // 离开这一页时协程取消了这一段也会跑完：打开的文件一定交出去或者关上
                val failed = withContext(Dispatchers.IO) {
                    try {
                        val batch = stage(context, uris, images)
                        if (stopped.get()) {
                            batch.files.forEach { it.file?.close() }
                            return@withContext null
                        }
                        val names = batch.files.map { it.name }
                        // 句柄交过去就归核心关
                        val files = batch.files.map { staged ->
                            val source = when (val bytes = staged.bytes) {
                                null -> SendSource.Fd(staged.file?.detachFd() ?: -1)
                                else -> SendSource.Bytes(bytes)
                            }
                            SendFile(staged.name, source)
                        }
                        val sent = runCatching {
                            if (files.isNotEmpty()) {
                                handle.sendFiles(files, object : SendListener {
                                    override fun progress(index: UInt, sent: ULong, total: ULong) {
                                        val at = index.toInt()
                                        progress.value = Sending(names.getOrElse(at) { "" }, at, names.size, sent.toLong(), total.toLong())
                                    }
                                })
                            }
                        }
                        when {
                            sent.isFailure -> sent.exceptionOrNull()?.reason()
                            stopped.get() -> null
                            files.isEmpty() -> unreadable
                            batch.unreadable > 0 -> unreadableSome
                            else -> null
                        }
                    } finally {
                        progress.value = null
                    }
                }
                notice = failed
            }
        }
    }
    val stopSending = {
        stopped.set(true)
        handle.cancelSend()
    }
    val pickImages = rememberLauncherForActivityResult(ActivityResultContracts.PickMultipleVisualMedia(SEND_IMAGES_MAX)) { sendPicked(it, true) }
    val pickFiles = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { sendPicked(it, false) }
    // 离开这个终端：正在传的停下，不往没人看着的终端里贴路径
    DisposableEffect(handle) { onDispose { stopSending() } }
    // 没发成的原因过一会儿自己收起
    LaunchedEffect(notice) {
        if (notice != null) {
            delay(8000)
            notice = null
        }
    }
    val attach: (() -> Unit)? = if (files && !readOnly) {
        { if (slept != null) notice = asleep else choosing = true }
    } else {
        null
    }

    Column(Modifier.fillMaxSize().windowInsetsPadding(WindowInsets.navigationBars.union(WindowInsets.ime))) {
        val shown = screen
        // 盖着对话时画面看不见，宽度的提示不用出
        val covered = transcript != null &&
            (readOnly || slept != null && !slept.waking && (slept.transcript || chat && slept.talkSaved))
        // 只看的画面不会因此改行数：提示占一行，不盖住第一行
        if (readOnly && !covered && shown != null && fit > 0 && shown.cols.toInt() > fit) {
            Strip(R.drawable.ic_monitor, stringResource(R.string.term_wide_still, shown.cols.toInt()))
        }
        Box(Modifier.weight(1f).fillMaxWidth()) {
            TermCanvas(
                shown,
                dim = slept != null,
                font = app.termFont,
                modifier = Modifier.fillMaxSize(),
                onFont = { app.setTermFont(it) },
                onSize = { cols, rows ->
                    fit = cols
                    handle.setView(cols.toUShort(), rows.toUShort())
                },
                onScroll = { lines, row, col -> handle.scroll(lines, row.toUInt(), col.toUInt()) },
                onTap = { if (live) focus.requestFocus() },
                onLongPress = if (nav == null) {
                    null
                } else {
                    { row, col ->
                        handle.linkAt(row.toUInt(), col.toUInt())?.let { spot ->
                            haptic.performHapticFeedback(HapticFeedbackType.LongPress)
                            // 不止一种认法的，先问主机上有哪个
                            if (spot.links.size == 1 && spot.best != null) {
                                pressed = spot.best
                            } else {
                                nav.scope.launch { pressed = call { nav.core.pickLink(nav.host, nav.place, spot) }.getOrNull() ?: spot.best }
                            }
                        }
                    }
                },
            )
            if (covered) transcript?.invoke()
            // 盖在画面上、不占它的高度：提示条出现、消失时终端行数不变，里面的程序不用跟着重画
            Column(Modifier.fillMaxWidth()) {
                if (shown != null && shown.wide && !covered) {
                    Strip(
                        R.drawable.ic_monitor,
                        stringResource(R.string.term_wide, shown.cols.toInt()),
                        action = stringResource(R.string.term_fit),
                        onAction = { handle.fit() },
                    )
                }
                if (!readOnly) {
                    when (val now = phase) {
                        is TermPhase.Connecting -> Strip(null, stringResource(R.string.term_connecting), spin = true)
                        is TermPhase.Exited -> {
                            val action = onReconnect?.let { stringResource(R.string.reconnect) }
                            when {
                                now.reason.isEmpty() -> Strip(R.drawable.ic_square, stringResource(R.string.term_exited))
                                now.connected -> Strip(
                                    R.drawable.ic_cloud_off,
                                    stringResource(R.string.ssh_lost, now.reason),
                                    action = action,
                                    onAction = { onReconnect?.invoke() },
                                )
                                else -> Strip(
                                    R.drawable.ic_triangle_alert,
                                    stringResource(R.string.ssh_failed, now.reason),
                                    action = action,
                                    onAction = { onReconnect?.invoke() },
                                )
                            }
                        }
                        is TermPhase.Lost -> Strip(
                            R.drawable.ic_cloud_off,
                            stringResource(R.string.term_lost),
                            action = onReconnect?.let { stringResource(R.string.reconnect) },
                            onAction = { onReconnect?.invoke() },
                        )
                        is TermPhase.Live -> {}
                    }
                }
                // 发文件的进度、没发成的原因也盖在画面上：传的这一会儿不改终端的行数
                val now = sending
                val warned = notice
                when {
                    now != null -> Strip(
                        null,
                        when {
                            now.name.isEmpty() -> stringResource(R.string.send_preparing)
                            now.count > 1 -> stringResource(R.string.send_uploading_n, now.name, now.index + 1, now.count, percent(now.sent, now.total))
                            else -> stringResource(R.string.send_uploading, now.name, percent(now.sent, now.total))
                        },
                        spin = true,
                        action = stringResource(R.string.cancel),
                        onAction = { stopSending() },
                    )
                    warned != null -> Strip(R.drawable.ic_triangle_alert, warned)
                }
            }
        }
        val failed = slept?.failed
        when {
            slept == null -> {}
            slept.waking -> Strip(null, stringResource(R.string.term_waking), spin = true)
            failed != null -> Strip(
                R.drawable.ic_triangle_alert,
                stringResource(R.string.term_wake_failed) + " · " + failed.trim().lines().last(),
                action = stringResource(R.string.retry),
                onAction = { handle.wake() },
            )
            else -> Strip(
                R.drawable.ic_moon,
                if (slept.freed > 0uL) stringResource(R.string.term_slept_freed, megabytes(slept.freed)) else stringResource(R.string.term_slept),
                trailing = stringResource(R.string.term_slept_hint),
            )
        }
        if (readOnly) return@Column
        val send = {
            handle.sendLine(draft)
            draft = ""
        }
        val attachable = live && sending == null
        if (land) {
            // 横屏：按键和输入框并成一行
            Box(Modifier.fillMaxWidth().height(1.dp).background(p.line))
            Row(
                Modifier.fillMaxWidth().background(p.bg).padding(start = 10.dp, end = 10.dp, top = 6.dp, bottom = 7.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                KeyBar(enabled = live, compact = true) { handle.sendKey(it) }
                InputBar(
                    draft,
                    { draft = it },
                    enabled = live,
                    focus = focus,
                    compact = true,
                    modifier = Modifier.weight(1f),
                    onAttach = attach,
                    attachable = attachable,
                    onSend = send,
                )
            }
        } else {
            KeyBar(enabled = live) { handle.sendKey(it) }
            InputBar(draft, { draft = it }, enabled = live, focus = focus, onAttach = attach, attachable = attachable, onSend = send)
        }
    }
    if (choosing) {
        Sheet(onDismiss = { choosing = false }) {
            MenuRow(R.drawable.ic_image, stringResource(R.string.send_images)) {
                choosing = false
                pickImages.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly))
            }
            MenuRow(R.drawable.ic_file, stringResource(R.string.send_files)) {
                choosing = false
                pickFiles.launch(arrayOf("*/*"))
            }
        }
    }
    val press = pressed
    if (press != null && nav != null) PressSheet(nav, press) { pressed = null }
}

private fun megabytes(bytes: ULong): String = "${(bytes.toLong() + (1 shl 19)) shr 20} MB"

/** 传了百分之几（还不知道一共多少时是 0）。 */
private fun percent(sent: Long, total: Long): Int = if (total <= 0) 0 else (sent * 100 / total).toInt().coerceIn(0, 100)

/** 画面上方、下方的一条说明（终端、对话共用）。 */
@Composable
internal fun Strip(
    @DrawableRes icon: Int?,
    text: String,
    spin: Boolean = false,
    trailing: String? = null,
    action: String? = null,
    lines: Int = 2,
    onAction: () -> Unit = {},
) {
    val p = kuai
    Row(
        Modifier.fillMaxWidth().heightIn(min = 34.dp).background(p.surf).padding(horizontal = 16.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (spin) Spinner(14.dp) else if (icon != null) Ico(icon, p.dim, size = 16.dp)
        Text(text, color = p.mute, fontSize = 12.5.sp, maxLines = lines, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
        if (trailing != null) Text(trailing, color = p.mute, fontSize = 12.5.sp)
        if (action != null) {
            Text(
                action,
                color = p.accText,
                fontSize = 13.sp,
                fontWeight = FontWeight.SemiBold,
                modifier = Modifier.clip(RoundedCornerShape(8.dp)).clickable(onClick = onAction).padding(horizontal = 8.dp, vertical = 4.dp),
            )
        }
    }
}

/**
 * 画终端：等宽的格子，每段文字一次画完（宽字符单独一段，占两格居中）。手机屏幕放得下几行几列告诉
 * 核心（`onSize`）；画面比屏幕宽（电脑最后操作过）时可以横着滑；竖着拖是往回翻；双指缩放调字号（`font`
 * 起始，松手后 `onFont` 记下）。比屏幕高时往上挪，挪出去的行裁掉，不画到顶栏上。
 */
@Composable
private fun TermCanvas(
    screen: Screen?,
    dim: Boolean,
    font: Float,
    modifier: Modifier,
    onFont: (Float) -> Unit,
    onSize: (Int, Int) -> Unit,
    onScroll: (lines: Int, row: Int, col: Int) -> Unit,
    onTap: () -> Unit,
    onLongPress: ((row: Int, col: Int) -> Unit)? = null,
) {
    val p = kuai
    val density = LocalDensity.current
    val colors = termColors(p)
    val paint = remember { Paint(Paint.ANTI_ALIAS_FLAG).apply { typeface = Typeface.MONOSPACE } }
    // 双指缩放调字号：缩放时只改这里的画面，松手后才按新的行列数改终端的大小（程序只重画一次），字号记下来
    var fontSp by remember { mutableFloatStateOf(font) }
    var pinching by remember { mutableStateOf(false) }
    val saveFont by rememberUpdatedState(onFont)
    paint.textSize = with(density) { fontSp.sp.toPx() }
    val cellW = paint.measureText("M")
    val metrics = paint.fontMetrics
    val cellH = floor((metrics.descent - metrics.ascent) * 1.25f)
    val baseline = (cellH - (metrics.descent - metrics.ascent)) / 2 - metrics.ascent
    val padX = with(density) { 12.dp.toPx() }
    val padY = with(density) { 10.dp.toPx() }

    BoxWithConstraints(
        modifier
            .clipToBounds()
            .background(colors.bg)
            // 两指按下时先于翻页、横滑、点按拿到事件并吃掉
            .pointerInput(Unit) {
                awaitEachGesture {
                    awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
                    do {
                        val event = awaitPointerEvent(PointerEventPass.Initial)
                        if (event.changes.count { it.pressed } >= 2) {
                            pinching = true
                            fontSp = (fontSp * event.calculateZoom()).coerceIn(Kuai.TERM_FONT_MIN, Kuai.TERM_FONT_MAX)
                            event.changes.forEach { it.consume() }
                        }
                    } while (event.changes.any { it.pressed })
                    if (pinching) {
                        pinching = false
                        saveFont(fontSp)
                    }
                }
            },
    ) {
        val wPx = with(density) { maxWidth.toPx() }
        val hPx = with(density) { maxHeight.toPx() }
        val viewCols = ((wPx - padX * 2) / cellW).toInt().coerceAtLeast(10)
        val viewRows = ((hPx - padY * 2) / cellH).toInt().coerceAtLeast(3)
        // 键盘弹出、收起时高度一帧帧地变：停稳了再告诉核心，里面的程序只重画一次（头一次量好马上说，好接上）
        val told = remember { booleanArrayOf(false) }
        LaunchedEffect(viewCols, viewRows, pinching) {
            if (pinching) return@LaunchedEffect
            if (told[0]) delay(150)
            told[0] = true
            onSize(viewCols, viewRows)
        }
        if (screen == null) return@BoxWithConstraints
        val shownNow by rememberUpdatedState(screen)
        val pressNow by rememberUpdatedState(onLongPress)
        val scrollNow by rememberUpdatedState(onScroll)
        val cols = screen.cols.toInt()
        val contentW = if (cols > viewCols) with(density) { (cols * cellW + padX * 2).toDp() } else maxWidth
        var drag by remember { mutableFloatStateOf(0f) }
        // 按在第几行第几列（坐标已含横滑的距离）：和下面画的时候一样往上挪
        fun cellAt(at: Offset, height: Int): Pair<Int, Int> {
            val top = topOf(shownNow, cellH, height.toFloat(), padY)
            return floor((at.y - top) / cellH).toInt() to floor((at.x - padX) / cellW).toInt()
        }
        Box(
            Modifier
                .fillMaxSize()
                .horizontalScroll(rememberScrollState())
                .pointerInput(cellW, cellH) {
                    // 占整屏的程序滚的是手指按下的那一块，拖到别处也还是它
                    var from = 0 to 0
                    detectVerticalDragGestures(
                        onDragStart = { at ->
                            val (row, col) = cellAt(at, size.height)
                            from = row.coerceIn(0, (shownNow.lines.size - 1).coerceAtLeast(0)) to
                                col.coerceIn(0, (shownNow.cols.toInt() - 1).coerceAtLeast(0))
                        },
                        onDragEnd = { drag = 0f },
                    ) { _, dy ->
                        drag += dy
                        val lines = (drag / cellH).toInt()
                        if (lines != 0) {
                            drag -= lines * cellH
                            scrollNow(lines, from.first, from.second)
                        }
                    }
                }
                .pointerInput(cellW, cellH, onLongPress != null) {
                    detectTapGestures(
                        onTap = { onTap() },
                        onLongPress = if (onLongPress == null) null else { at ->
                            val (row, col) = cellAt(at, size.height)
                            if (row >= 0 && col >= 0 && row < shownNow.lines.size) pressNow?.invoke(row, col)
                        },
                    )
                },
        ) {
            Canvas(Modifier.width(contentW).fillMaxHeight().alpha(if (dim) 0.5f else 1f)) {
                val c = drawContext.canvas.nativeCanvas
                val top = topOf(screen, cellH, size.height, padY)
                screen.lines.forEachIndexed { row, line ->
                    val y = top + row * cellH
                    for (run in line.runs) {
                        val x = padX + run.col.toInt() * cellW
                        val w = run.cells.toInt() * cellW
                        if (run.bg != 0u) {
                            paint.color = run.bg.toInt()
                            c.drawRect(x, y, x + w, y + cellH, paint)
                        }
                        paint.color = run.fg.toInt()
                        paint.isFakeBoldText = run.bold
                        paint.textSkewX = if (run.italic) -0.2f else 0f
                        paint.isUnderlineText = run.underline
                        paint.isStrikeThruText = run.strike
                        val tx = if (run.wide) x + (w - paint.measureText(run.text)) / 2 else x
                        c.drawText(run.text, tx, y + baseline, paint)
                    }
                }
                paint.isFakeBoldText = false
                paint.textSkewX = 0f
                paint.isUnderlineText = false
                paint.isStrikeThruText = false
                val row = screen.cursorRow
                if (row >= 0) {
                    val x = padX + screen.cursorCol.toInt() * cellW
                    val y = top + row * cellH
                    paint.color = colors.cursor
                    paint.alpha = 150
                    c.drawRect(x, y, x + cellW, y + cellH, paint)
                    paint.alpha = 255
                }
            }
        }
    }
}

/** 第一行画在哪：行数比屏幕多（电脑上的窗口更高）时往上挪，让光标那一行（没有光标时最后一行有字的）露出来。 */
private fun topOf(screen: Screen, cellH: Float, height: Float, padY: Float): Float {
    val anchor = if (screen.cursorRow >= 0) screen.cursorRow else screen.lines.indexOfLast { it.runs.isNotEmpty() }
    return padY - ((anchor + 1) * cellH - (height - padY * 2)).coerceAtLeast(0f)
}

/** 底色、光标：和核心里的默认颜色一致（fr-mobile 的 term.rs）。 */
private class TermColors(val bg: Color, val cursor: Int)

@Composable
private fun termColors(p: Palette) = remember(p) {
    TermColors(p.termBg, if (p.dark) 0xFFD7DAE0.toInt() else 0xFF383A42.toInt())
}

/** 按键栏：竖屏时占满一行；[compact]（横屏，和输入框并排）时每个键定宽。 */
@Composable
private fun KeyBar(enabled: Boolean, compact: Boolean = false, onKey: (TermKey) -> Unit) {
    val p = kuai
    val key = if (p.dark) Color(0xFF23252A) else Color.White
    val keyLine = if (p.dark) Color(0xFF33363D) else Color(0xFFD9DCE2)
    Row(
        if (compact) Modifier else Modifier.fillMaxWidth().background(p.bg).padding(start = 10.dp, end = 10.dp, top = 8.dp),
        horizontalArrangement = Arrangement.spacedBy(5.dp),
    ) {
        KEYS.forEach { k ->
            Box(
                Modifier
                    .then(if (compact) Modifier.width(48.dp * k.weight) else Modifier.weight(k.weight))
                    .height(40.dp)
                    .clip(RoundedCornerShape(10.dp))
                    .background(key)
                    .border(1.dp, keyLine, RoundedCornerShape(10.dp))
                    .clickable(enabled = enabled) { onKey(k.key) }
                    .semantics { contentDescription = k.name },
                contentAlignment = Alignment.Center,
            ) {
                val tint = if (enabled) p.fg else p.mute
                if (k.label.isEmpty()) {
                    Ico(R.drawable.ic_corner_down_left, tint, size = 18.dp)
                } else {
                    // 字号调大时也排在一行：放不下就缩小。箭头只有一个字，画大一点
                    val largest = if (k.label.length == 1) 15.sp else 11.5.sp
                    Text(
                        k.label,
                        color = tint,
                        fontWeight = FontWeight.SemiBold,
                        fontFamily = FontFamily.Monospace,
                        maxLines = 1,
                        softWrap = false,
                        autoSize = TextAutoSize.StepBased(minFontSize = 8.sp, maxFontSize = largest, stepSize = 0.5.sp),
                        modifier = Modifier.padding(horizontal = 2.dp),
                    )
                }
            }
        }
    }
}

/** 输入框：竖屏时自带四周的留白；[compact]（横屏，和按键并排）时矮一些、不留白。[onAttach] 不为空时
 * 左边有回形针（发图片、文件），[attachable] 为假时点不动。 */
@Composable
private fun InputBar(
    value: String,
    onChange: (String) -> Unit,
    enabled: Boolean,
    focus: FocusRequester,
    compact: Boolean = false,
    modifier: Modifier = Modifier,
    onAttach: (() -> Unit)? = null,
    attachable: Boolean = false,
    onSend: () -> Unit,
) {
    val p = kuai
    val send = stringResource(R.string.send)
    val start = when {
        onAttach != null -> if (compact) 3.dp else 4.dp
        compact -> 16.dp
        else -> 18.dp
    }
    Row(
        modifier
            .then(if (compact) Modifier else Modifier.background(p.bg).padding(start = 12.dp, end = 12.dp, top = 8.dp, bottom = 10.dp))
            .fillMaxWidth()
            .clip(RoundedCornerShape(26.dp))
            .background(p.surf)
            .border(1.dp, p.line, RoundedCornerShape(26.dp))
            .padding(start = start, end = if (compact) 5.dp else 6.dp, top = if (compact) 4.dp else 6.dp, bottom = if (compact) 4.dp else 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (onAttach != null) {
            val attach = stringResource(R.string.term_attach)
            Box(
                Modifier
                    .size(if (compact) 34.dp else 40.dp)
                    .clip(CircleShape)
                    .clickable(enabled = attachable, onClick = onAttach)
                    .semantics { contentDescription = attach },
                contentAlignment = Alignment.Center,
            ) {
                Ico(R.drawable.ic_paperclip, p.mute.copy(alpha = if (attachable) 1f else 0.45f), size = if (compact) 18.dp else 20.dp)
            }
            Spacer(Modifier.width(4.dp))
        }
        val hint = stringResource(R.string.term_input_hint)
        BasicTextField(
            value = value,
            onValueChange = onChange,
            enabled = enabled,
            singleLine = true,
            textStyle = TextStyle(color = p.fg, fontSize = if (compact) 14.sp else 15.sp, fontFamily = FontFamily.Monospace),
            cursorBrush = SolidColor(p.acc),
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Send, autoCorrectEnabled = false),
            keyboardActions = KeyboardActions(onSend = { onSend() }),
            modifier = Modifier.weight(1f).focusRequester(focus),
            decorationBox = { field ->
                Box(Modifier.heightIn(min = if (compact) 34.dp else 40.dp), contentAlignment = Alignment.CenterStart) {
                    if (value.isEmpty()) Text(hint, color = p.mute, fontSize = if (compact) 14.sp else 15.sp, fontFamily = FontFamily.Monospace, maxLines = 1)
                    field()
                }
            },
        )
        Spacer(Modifier.width(8.dp))
        Box(
            Modifier
                .size(if (compact) 32.dp else 40.dp)
                .clip(CircleShape)
                .background(if (enabled) p.accFill else p.high)
                .clickable(enabled = enabled, onClick = onSend)
                .semantics { contentDescription = send },
            contentAlignment = Alignment.Center,
        ) {
            Ico(R.drawable.ic_arrow_up, if (enabled) p.onAcc else p.mute, size = if (compact) 17.dp else 20.dp)
        }
    }
}
