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
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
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
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalLifecycleOwner
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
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
    Column(Modifier.fillMaxSize().background(if (granted) androidx.compose.ui.graphics.Color.Black else p.bg).statusBarsPadding()) {
        // 相机画面上一律是深色的样子
        CompositionLocalProvider(LocalPalette provides if (granted) DarkPalette else p) { TopBar(stringResource(R.string.scan_title), onClose, close = true) }
        Box(Modifier.weight(1f).fillMaxWidth(), contentAlignment = Alignment.Center) {
            when {
                granted -> {
                    Camera(onText)
                    Box(
                        Modifier
                            .size(250.dp)
                            .border(3.dp, androidx.compose.ui.graphics.Color.White.copy(alpha = 0.9f), RoundedCornerShape(22.dp)),
                    )
                }
                asked -> Empty(
                    icon = R.drawable.ic_camera,
                    title = stringResource(R.string.camera_needed),
                    body = stringResource(R.string.camera_needed_body),
                    action = stringResource(R.string.grant),
                    onAction = { ask.launch(Manifest.permission.CAMERA) },
                )
                else -> {}
            }
        }
        Column(
            Modifier.fillMaxWidth().navigationBarsPadding().padding(start = 24.dp, end = 24.dp, top = 16.dp, bottom = 28.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Text(
                stringResource(R.string.scan_hint),
                color = if (granted) androidx.compose.ui.graphics.Color.White else p.mute,
                fontSize = 14.5.sp,
                lineHeight = 23.sp,
                textAlign = TextAlign.Center,
            )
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
            val view = PreviewView(ctx)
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
    val p = kuai
    Column(Modifier.fillMaxSize().statusBarsPadding().imePadding()) {
        TopBar(stringResource(R.string.add_host), onBack)
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState())) {
            SectionLabel(stringResource(R.string.hosts_to_access), first = true)
            HostList(plan, plan.hosts)
            SectionLabel(stringResource(R.string.phone_name))
            BasicTextField(
                value = name,
                onValueChange = { onName(it.take(40)) },
                singleLine = true,
                textStyle = TextStyle(color = p.fg, fontSize = 16.sp),
                cursorBrush = SolidColor(p.fg),
                modifier = Modifier
                    .padding(horizontal = EDGE)
                    .fillMaxWidth()
                    .field()
                    .padding(horizontal = 16.dp, vertical = 15.dp),
            )
            Row(
                Modifier.padding(start = EDGE, end = EDGE, top = 14.dp),
                horizontalArrangement = Arrangement.spacedBy(9.dp),
            ) {
                Ico(R.drawable.ic_shield_check, p.mute, size = 17.dp, modifier = Modifier.padding(top = 2.dp))
                Text(stringResource(R.string.hub_key_checked, plan.hub.name), color = p.mute, fontSize = 14.5.sp, lineHeight = 21.sp)
            }
        }
        Box(Modifier.navigationBarsPadding().padding(start = 20.dp, end = 20.dp, top = 8.dp, bottom = 16.dp)) {
            Btn(stringResource(R.string.add), kind = Kind.MAIN, wide = true, onClick = onGo)
        }
    }
}

/** 一步做完了、在做、还没到。 */
private enum class Mark { OK, RUN, TODO }

@Composable
private fun RunScreen(plan: PairPlan, progress: Progress, onCancel: () -> Unit) {
    val p = kuai
    val code by progress.code.collectAsState()
    val step by progress.step.collectAsState()
    val viaJump by progress.viaJump.collectAsState()
    val hub = plan.hub.name
    Column(Modifier.fillMaxSize().statusBarsPadding()) {
        Text(
            stringResource(R.string.pair_running),
            color = p.fg,
            fontSize = 24.sp,
            lineHeight = 34.sp,
            fontWeight = FontWeight.SemiBold,
            modifier = Modifier.padding(start = EDGE, end = EDGE, top = 11.dp, bottom = 11.dp),
        )
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState())) {
            // 等电脑上允许：显示确认码
            if (step == PairStep.Waiting && code.isNotEmpty()) {
                Column(
                    Modifier.fillMaxWidth().padding(vertical = 20.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    Text(stringResource(R.string.confirm_code), color = p.mute, fontSize = 14.5.sp)
                    Spacer(Modifier.height(10.dp))
                    Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        code.forEach {
                            Box(
                                Modifier.size(54.dp, 64.dp).background(well, RoundedCornerShape(17.dp)),
                                contentAlignment = Alignment.Center,
                            ) {
                                Text(it.toString(), color = p.fg, fontSize = 32.sp, fontWeight = FontWeight.SemiBold, fontFamily = FontFamily.Monospace)
                            }
                        }
                    }
                    Spacer(Modifier.height(12.dp))
                    Text(stringResource(R.string.confirm_on_computer), color = p.mute, fontSize = 14.5.sp)
                }
            }
            when (val s = step) {
                PairStep.Connecting -> StepLine(Mark.RUN, stringResource(R.string.connecting_to, hub))
                PairStep.Waiting -> {
                    StepLine(Mark.OK, stringResource(R.string.pair_connected_to, hub))
                    StepLine(Mark.OK, stringResource(R.string.pair_key_matches))
                    StepLine(Mark.RUN, stringResource(R.string.step_waiting))
                }
                else -> {
                    val jump = plan.jump?.name?.takeIf { viaJump }
                    StepLine(Mark.OK, stringResource(R.string.pair_allowed))
                    StepLine(
                        if (s is PairStep.Testing) Mark.RUN else Mark.OK,
                        jump?.let { stringResource(R.string.pair_testing_via, it, hub) } ?: stringResource(R.string.pair_testing, hub),
                    )
                    StepLine(
                        when (s) {
                            is PairStep.Testing -> Mark.TODO
                            PairStep.Listing -> Mark.RUN
                            else -> Mark.OK
                        },
                        stringResource(R.string.pair_listing),
                    )
                }
            }
        }
        Box(Modifier.navigationBarsPadding().padding(start = 20.dp, end = 20.dp, top = 8.dp, bottom = 16.dp)) {
            Btn(stringResource(R.string.cancel), wide = true, onClick = onCancel)
        }
    }
}

@Composable
private fun StepLine(mark: Mark, text: String) {
    val p = kuai
    Row(
        Modifier.fillMaxWidth().heightIn(min = 48.dp).padding(horizontal = EDGE, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Box(Modifier.size(24.dp), contentAlignment = Alignment.Center) {
            when (mark) {
                Mark.OK -> Ico(R.drawable.ic_check, p.fg, size = 20.dp)
                Mark.RUN -> Sticks(20.dp)
                Mark.TODO -> Box(Modifier.size(8.dp).background(p.f2, CircleShape))
            }
        }
        Text(text, color = if (mark == Mark.TODO) p.mute else p.fg)
    }
}

@Composable
private fun DoneScreen(plan: PairPlan, hosts: List<String>, onClose: () -> Unit) {
    val p = kuai
    Column(Modifier.fillMaxSize().statusBarsPadding()) {
        Column(
            Modifier.weight(1f).verticalScroll(rememberScrollState()).padding(top = 48.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Ico(R.drawable.ic_check, p.fg, size = 30.dp)
            Spacer(Modifier.height(18.dp))
            Text(
                stringResource(R.string.pair_added, hosts.size + 1),
                color = p.fg,
                fontSize = 19.sp,
                lineHeight = 28.sp,
                fontWeight = FontWeight.SemiBold,
            )
            Spacer(Modifier.height(20.dp))
            HostList(plan, hosts)
        }
        Box(Modifier.navigationBarsPadding().padding(start = 20.dp, end = 20.dp, top = 8.dp, bottom = 16.dp)) {
            Btn(stringResource(R.string.done), kind = Kind.MAIN, wide = true, onClick = onClose)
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
    Column(Modifier.fillMaxSize().statusBarsPadding()) {
        TopBar(stringResource(R.string.add_host), onClose, close = true)
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState())) {
            Empty(icon = R.drawable.ic_circle_x, title = title, body = body, bad = true)
        }
        Column(
            Modifier.navigationBarsPadding().padding(start = 20.dp, end = 20.dp, bottom = 16.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Btn(primary, kind = Kind.MAIN, wide = true, onClick = onPrimary)
            Btn(secondary, wide = true, onClick = onClose)
        }
    }
}
