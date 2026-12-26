package io.github.finmoor.kuai.ui

import android.Manifest
import android.content.pm.ApplicationInfo
import android.content.pm.PackageManager
import android.graphics.BitmapFactory
import android.os.Build
import android.provider.Settings
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.camera.core.CameraSelector
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.Preview
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.camera.view.PreviewView
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.rotate
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalLifecycleOwner
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.content.ContextCompat
import com.google.zxing.BarcodeFormat
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.LuminanceSource
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.RGBLuminanceSource
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader
import io.github.finmoor.kuai.Kuai
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.PairListener
import io.github.finmoor.kuai.core.PairPlan
import io.github.finmoor.kuai.core.PairStep
import java.io.File
import java.util.concurrent.Executors
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** 添加主机走到哪一屏。 */
private sealed interface Stage {
    data object Scan : Stage
    data class Confirm(val text: String, val plan: PairPlan) : Stage
    data class Run(val text: String, val plan: PairPlan) : Stage
    data class Done(val plan: PairPlan, val hosts: List<String>) : Stage
    /** 登记好了、试连没成：可以重试，不用重新扫码 */
    data class TryFail(val text: String, val plan: PairPlan, val reason: String) : Stage
    /** 还没登记就连不上跳板机、电脑：同一个二维码再添加一次 */
    data class RunFail(val text: String, val plan: PairPlan, val reason: String) : Stage
    data class Fail(val title: String, val body: String) : Stage
}

/** 核心推来的进度（在 Rust 的线程上写）。失败不记：结果另有一屏。 */
private class Progress(first: PairStep = PairStep.Connecting) : PairListener {
    val code = MutableStateFlow("")
    val step = MutableStateFlow(first)
    /** 试连经跳板机 */
    val viaJump = MutableStateFlow(false)
    /** 点了「取消」：核心停下、不存下电脑 */
    @Volatile var stopped = false

    override fun cancelled(): Boolean = stopped

    override fun code(code: String) {
        this.code.value = code
    }

    override fun step(step: PairStep) {
        if (step is PairStep.Testing) viaJump.value = step.jump
        if (step !is PairStep.Failed) this.step.value = step
    }
}

/** 扫码添加电脑：扫码 → 核对 → 添加（确认码、等电脑上允许、试连、读主机列表）→ 结果。 */
@Composable
fun PairScreen(app: Kuai, onClose: () -> Unit) {
    val core = app.core ?: return
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var stage by remember { mutableStateOf<Stage>(Stage.Scan) }
    var name by remember { mutableStateOf(deviceName(context)) }
    var progress by remember { mutableStateOf(Progress()) }
    val readFailed = stringResource(R.string.pair_not_kuai)
    val failTitle = stringResource(R.string.pair_failed)
    // 添加中返回即取消（同「取消」按钮）
    BackHandler {
        when (stage) {
            is Stage.Confirm, is Stage.Fail -> stage = Stage.Scan
            is Stage.Run -> {
                progress.stopped = true
                onClose()
            }
            else -> onClose()
        }
    }
    fun scanned(text: String) {
        if (stage !is Stage.Scan) return
        stage = runCatching { core.pairRead(text) }.fold(
            { Stage.Confirm(text, it) },
            { Stage.Fail(readFailed, it.reason()) },
        )
    }
    // `retry`：登记过了，只重新试连、读主机列表
    fun run(text: String, plan: PairPlan, retry: Boolean) {
        val listener = Progress(if (retry) PairStep.Testing(false) else PairStep.Connecting)
        progress = listener
        stage = Stage.Run(text, plan)
        scope.launch {
            val result = withContext(Dispatchers.IO) {
                runCatching { if (retry) core.pairRetry(text, listener) else core.pairRun(text, name, listener) }
            }
            if (listener.stopped) return@launch
            stage = result.fold(
                { done ->
                    when (val failed = done.failed) {
                        null -> Stage.Done(plan, done.hosts)
                        else -> if (done.registered) Stage.TryFail(text, plan, failed) else Stage.RunFail(text, plan, failed)
                    }
                },
                { Stage.Fail(failTitle, it.reason()) },
            )
        }
    }
    Box(Modifier.fillMaxSize().background(kuai.bg)) {
        when (val s = stage) {
            Stage.Scan -> ScanScreen(onClose = onClose, onText = ::scanned)
            is Stage.Confirm -> ConfirmScreen(
                plan = s.plan,
                name = name,
                onName = { name = it },
                onBack = { stage = Stage.Scan },
                onGo = { run(s.text, s.plan, retry = false) },
            )
            is Stage.Run -> RunScreen(s.plan, progress) {
                progress.stopped = true
                onClose()
            }
            is Stage.Done -> DoneScreen(s.plan, s.hosts, onClose)
            is Stage.TryFail -> FailScreen(
                title = stringResource(R.string.pair_try_failed),
                body = s.reason,
                primary = stringResource(R.string.retry),
                onPrimary = { run(s.text, s.plan, retry = true) },
                secondary = stringResource(R.string.cancel),
                onClose = onClose,
            )
            is Stage.RunFail -> FailScreen(
                title = failTitle,
                body = s.reason,
                primary = stringResource(R.string.retry),
                onPrimary = { run(s.text, s.plan, retry = false) },
                secondary = stringResource(R.string.cancel),
                onClose = onClose,
            )
            is Stage.Fail -> FailScreen(
                title = s.title,
                body = s.body,
                primary = stringResource(R.string.rescan),
                onPrimary = { stage = Stage.Scan },
                secondary = stringResource(R.string.close),
                onClose = onClose,
            )
        }
    }
}

/** 默认的手机名称：系统设置里的设备名称，没有用型号。 */
private fun deviceName(context: android.content.Context): String =
    Settings.Global.getString(context.contentResolver, Settings.Global.DEVICE_NAME)
        ?.takeIf { it.isNotBlank() }
        ?: Build.MODEL

// ---------- 扫码 ----------

@Composable
private fun ScanScreen(onClose: () -> Unit, onText: (String) -> Unit) {
    val p = kuai
    val context = LocalContext.current
    var granted by remember {
        mutableStateOf(ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED)
    }
    var asked by remember { mutableStateOf(false) }
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {
        granted = it
        asked = true
    }
    LaunchedEffect(Unit) { if (!granted) ask.launch(Manifest.permission.CAMERA) }
    Page(head = { TopBar(stringResource(R.string.add_host), onClose, close = true) }) { pad ->
        Rolling(pad) {
            if (!granted) {
                if (!asked) return@Rolling
                return@Rolling Empty(
                    icon = R.drawable.ic_camera,
                    title = stringResource(R.string.camera_needed),
                    body = stringResource(R.string.camera_needed_body),
                    action = stringResource(R.string.grant),
                    onAction = { ask.launch(Manifest.permission.CAMERA) },
                )
            }
            Middle {
                Box(Modifier.padding(top = 34.dp).size(268.dp).clip(RoundedCornerShape(40.dp)).background(Color.Black)) {
                    Camera(onText)
                    Corners()
                }
                Headline(stringResource(R.string.scan_title))
                Said(stringResource(R.string.scan_hint))
                // 调试版：模拟器没有能对准屏幕的相机，从 adb 推进外部目录的 pair.png（截图）或 pair.txt 读
                if (context.applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE != 0) {
                    Text(
                        "pair.png / pair.txt",
                        color = p.dim,
                        fontSize = 13.sp,
                        modifier = Modifier.padding(top = 14.dp).clickable {
                            readDebug(context)?.let(onText)
                        },
                    )
                }
            }
        }
    }
}

/** 取景框的四个角。 */
@Composable
private fun Corners() {
    Canvas(Modifier.fillMaxSize().padding(27.dp)) {
        val (leg, round, width) = Triple(22.dp.toPx(), 24.dp.toPx(), 3.dp.toPx())
        // 左上角的画四次，每次转 90 度
        val corner = Path().apply {
            moveTo(0f, round + leg)
            lineTo(0f, round)
            arcTo(Rect(0f, 0f, round * 2, round * 2), 180f, 90f, false)
            lineTo(round + leg, 0f)
        }
        repeat(4) { rotate(90f * it) { drawPath(corner, Color.White, style = Stroke(width, cap = StrokeCap.Round)) } }
    }
}

/** 居中排的一屏。 */
@Composable
private fun Middle(content: @Composable ColumnScope.() -> Unit) =
    Column(Modifier.fillMaxWidth().padding(horizontal = 30.dp), horizontalAlignment = Alignment.CenterHorizontally, content = content)

@Composable
private fun Headline(text: String) {
    Text(
        text,
        color = kuai.fg,
        fontSize = 21.sp,
        lineHeight = 30.sp,
        fontWeight = FontWeight.SemiBold,
        textAlign = TextAlign.Center,
        modifier = Modifier.padding(top = 28.dp, bottom = 4.dp).semantics { heading() },
    )
}

@Composable
private fun Said(text: String) = Text(text, color = kuai.mute, fontSize = 15.sp, lineHeight = 23.sp, textAlign = TextAlign.Center)

private fun readDebug(context: android.content.Context): String? {
    val dir = context.getExternalFilesDir(null) ?: return null
    File(dir, "pair.txt").takeIf { it.exists() }?.let { return it.readText().trim() }
    val png = File(dir, "pair.png").takeIf { it.exists() } ?: return null
    val bitmap = BitmapFactory.decodeFile(png.path) ?: return null
    val pixels = IntArray(bitmap.width * bitmap.height)
    bitmap.getPixels(pixels, 0, bitmap.width, 0, 0, bitmap.width, bitmap.height)
    return decode(RGBLuminanceSource(bitmap.width, bitmap.height, pixels))
}

private val HINTS = mapOf(
    DecodeHintType.POSSIBLE_FORMATS to listOf(BarcodeFormat.QR_CODE),
    DecodeHintType.TRY_HARDER to true,
)

/** 认一帧里的二维码；没有是 null。 */
private fun decode(source: LuminanceSource): String? = try {
    QRCodeReader().decode(BinaryBitmap(HybridBinarizer(source)), HINTS).text
} catch (_: Exception) {
    null
}

/** 相机预览，逐帧认二维码（ZXing，不依赖 Google 服务）。认出一次就交出去。 */
@Composable
private fun Camera(onText: (String) -> Unit) {
    val context = LocalContext.current
    val owner = LocalLifecycleOwner.current
    val analyzer = remember { Executors.newSingleThreadExecutor() }
    var found by remember { mutableStateOf(false) }
    val main = ContextCompat.getMainExecutor(context)
    DisposableEffect(Unit) { onDispose { analyzer.shutdown() } }
    AndroidView(
        modifier = Modifier.fillMaxSize(),
        factory = { ctx ->
            // 画在 TextureView 上：别的不照圆角裁
            val view = PreviewView(ctx).apply { implementationMode = PreviewView.ImplementationMode.COMPATIBLE }
            val future = ProcessCameraProvider.getInstance(ctx)
            future.addListener({
                val provider = future.get()
                val preview = Preview.Builder().build().also { it.surfaceProvider = view.surfaceProvider }
                val analysis = ImageAnalysis.Builder()
                    .setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST)
                    .build()
                analysis.setAnalyzer(analyzer) { image ->
                    val text = image.use {
                        val plane = it.planes[0]
                        val buffer = plane.buffer
                        val bytes = ByteArray(buffer.remaining()).also(buffer::get)
                        decode(PlanarYUVLuminanceSource(bytes, plane.rowStride, it.height, 0, 0, it.width, it.height, false))
                    }
                    if (text != null) {
                        main.execute {
                            if (!found) {
                                found = true
                                onText(text)
                            }
                        }
                    }
                }
                provider.unbindAll()
                provider.bindToLifecycle(owner, CameraSelector.DEFAULT_BACK_CAMERA, preview, analysis)
            }, main)
            view
        },
        onRelease = {
            runCatching { ProcessCameraProvider.getInstance(context).get().unbindAll() }
        },
    )
}

// ---------- 核对、添加、结果 ----------

/** 电脑一行（账户、线路），经它连接的主机各一行。 */
@Composable
private fun HostList(plan: PairPlan, hosts: List<String>) {
    val route = plan.jump?.let { stringResource(R.string.route_or_jump, it.name) } ?: stringResource(R.string.route_direct)
    RowItem(plan.hub.name, sub = "${plan.hub.account} · $route", icon = R.drawable.ic_monitor)
    val via = stringResource(R.string.route_hub, plan.hub.name)
    hosts.forEach { RowItem(it, sub = via, icon = R.drawable.ic_server) }
}

@Composable
private fun ConfirmScreen(plan: PairPlan, name: String, onName: (String) -> Unit, onBack: () -> Unit, onGo: () -> Unit) {
    Page(
        head = { TopBar(stringResource(R.string.add_host), onBack) },
        foot = { Btn(stringResource(R.string.add), kind = Kind.MAIN, wide = true, onClick = onGo) },
    ) { pad ->
        FormBody(pad) {
            Column(Modifier.outdent()) {
                SectionLabel(stringResource(R.string.hosts_to_access), first = true)
                HostList(plan, plan.hosts)
            }
            FormField(stringResource(R.string.phone_name), name, { onName(it.take(40)) }, Modifier.padding(top = 6.dp), mono = false)
            Text(
                stringResource(R.string.hub_key_checked, plan.hub.name),
                color = kuai.mute,
                fontSize = 14.5.sp,
                lineHeight = 23.sp,
                modifier = Modifier.padding(top = 14.dp),
            )
        }
    }
}

/** 一步做完了、在做、还没到。 */
private enum class Turn { OK, NOW, LATER }

/** 正在添加：等电脑上允许时，最上面是确认码。 */
@Composable
private fun RunScreen(plan: PairPlan, progress: Progress, onCancel: () -> Unit) {
    val code by progress.code.collectAsState()
    val step by progress.step.collectAsState()
    val viaJump by progress.viaJump.collectAsState()
    val hub = plan.hub.name
    Page(
        head = { TopBar(stringResource(R.string.add_host), onCancel, close = true) },
        foot = { Btn(stringResource(R.string.cancel), kind = Kind.SOFT, wide = true, onClick = onCancel) },
    ) { pad ->
        Rolling(pad) {
            Middle {
                val asks = step == PairStep.Waiting && code.isNotEmpty()
                Box(Modifier.padding(top = 46.dp).heightIn(min = 78.dp), contentAlignment = Alignment.Center) {
                    if (asks) {
                        val label = stringResource(R.string.confirm_code)
                        // 两位一组，好念
                        Text(
                            code.chunked(2).joinToString(" "),
                            color = kuai.fg,
                            fontSize = 54.sp,
                            lineHeight = 64.sp,
                            letterSpacing = 2.sp,
                            fontWeight = FontWeight.SemiBold,
                            style = TextStyle(fontFeatureSettings = "tnum"),
                            maxLines = 1,
                            modifier = Modifier.semantics { contentDescription = "$label $code" },
                        )
                    } else {
                        Mark(72.dp)
                    }
                }
                Headline(stringResource(if (asks) R.string.confirm_on_computer else R.string.pair_running))
                Column(Modifier.padding(top = 26.dp), verticalArrangement = Arrangement.spacedBy(9.dp)) {
                    val now = step
                    if (now == PairStep.Connecting) return@Column StepLine(Turn.NOW, stringResource(R.string.connecting_to, hub))
                    StepLine(Turn.OK, stringResource(R.string.pair_connected_to, hub))
                    StepLine(Turn.OK, stringResource(R.string.pair_key_matches))
                    if (now == PairStep.Waiting) return@Column StepLine(Turn.NOW, stringResource(R.string.step_waiting))
                    StepLine(Turn.OK, stringResource(R.string.pair_allowed))
                    val jump = plan.jump?.name?.takeIf { viaJump }
                    StepLine(
                        if (now is PairStep.Testing) Turn.NOW else Turn.OK,
                        jump?.let { stringResource(R.string.pair_testing_via, it, hub) } ?: stringResource(R.string.pair_testing, hub),
                    )
                    StepLine(
                        when (now) {
                            is PairStep.Testing -> Turn.LATER
                            PairStep.Listing -> Turn.NOW
                            else -> Turn.OK
                        },
                        stringResource(R.string.pair_listing),
                    )
                }
            }
        }
    }
}

@Composable
private fun StepLine(turn: Turn, text: String) {
    val p = kuai
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Box(Modifier.size(18.dp), contentAlignment = Alignment.Center) {
            when (turn) {
                Turn.OK -> Ico(R.drawable.ic_check, p.mute, size = 18.dp)
                Turn.NOW -> Sticks(18.dp)
                Turn.LATER -> Box(Modifier.size(6.dp).background(p.dim, CircleShape))
            }
        }
        val color = when (turn) {
            Turn.OK -> p.mute
            Turn.NOW -> p.fg
            Turn.LATER -> p.dim
        }
        Text(text, color = color, fontSize = 15.5.sp, lineHeight = 24.sp)
    }
}

@Composable
private fun DoneScreen(plan: PairPlan, hosts: List<String>, onClose: () -> Unit) {
    Page(
        head = { TopBar(stringResource(R.string.add_host), onClose, close = true) },
        foot = { Btn(stringResource(R.string.done), kind = Kind.MAIN, wide = true, onClick = onClose) },
    ) { pad ->
        Rolling(pad) {
            Middle {
                Box(Modifier.padding(top = 46.dp)) { Mark(72.dp) }
                Headline(stringResource(R.string.pair_added, hosts.size + 1))
            }
            Spacer(Modifier.height(20.dp))
            HostList(plan, hosts)
        }
    }
}

@Composable
private fun FailScreen(
    title: String,
    body: String,
    primary: String,
    onPrimary: () -> Unit,
    secondary: String,
    onClose: () -> Unit,
) {
    Page(
        head = { TopBar(stringResource(R.string.add_host), onClose, close = true) },
        foot = {
            FootColumn {
                Btn(secondary, kind = Kind.SOFT, wide = true, onClick = onClose)
                Btn(primary, kind = Kind.MAIN, wide = true, onClick = onPrimary)
            }
        },
    ) { pad -> Rolling(pad) { Empty(icon = R.drawable.ic_circle_x, title = title, body = body, bad = true) } }
}
