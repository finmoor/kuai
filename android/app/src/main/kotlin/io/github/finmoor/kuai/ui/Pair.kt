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
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalLifecycleOwner
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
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
import io.github.finmoor.kuai.core.PairHost
import io.github.finmoor.kuai.core.PairListener
import io.github.finmoor.kuai.core.PairPlan
import io.github.finmoor.kuai.core.PairResult
import io.github.finmoor.kuai.core.PairStep
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File
import java.util.concurrent.Executors

/** 添加主机走到哪一屏。 */
private sealed interface Stage {
    data object Scan : Stage
    data class Confirm(val text: String, val plan: PairPlan) : Stage
    data class Run(val text: String, val plan: PairPlan) : Stage
    data class Done(val plan: PairPlan, val result: PairResult) : Stage
    data class Fail(val title: String, val body: String) : Stage
}

/** 核心推来的进度（在 Rust 的线程上写）。 */
private class Progress : PairListener {
    val code = MutableStateFlow("")
    val steps = MutableStateFlow<Map<UInt, PairStep>>(emptyMap())

    override fun code(code: String) {
        this.code.value = code
    }

    override fun step(index: UInt, step: PairStep) {
        steps.update { it + (index to step) }
    }
}

/** 跳板机在进度里的序号（核心的 `JUMP_INDEX`）。 */
private const val JUMP = UInt.MAX_VALUE

/** 扫码添加主机：扫码 → 核对 → 添加（确认码、等电脑上允许、试连）→ 结果。 */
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
    BackHandler(enabled = stage !is Stage.Run) {
        if (stage is Stage.Confirm || stage is Stage.Fail) stage = Stage.Scan else onClose()
    }
    fun scanned(text: String) {
        if (stage !is Stage.Scan) return
        stage = runCatching { core.pairRead(text) }.fold(
            { Stage.Confirm(text, it) },
            { Stage.Fail(readFailed, it.reason()) },
        )
    }
    fun run(text: String, plan: PairPlan) {
        val listener = Progress()
        progress = listener
        stage = Stage.Run(text, plan)
        scope.launch {
            val result = withContext(Dispatchers.IO) { runCatching { core.pairRun(text, name, listener) } }
            stage = result.fold(
                { done ->
                    if (done.added > 0u) {
                        app.reload()
                        Stage.Done(plan, done)
                    } else {
                        Stage.Fail(failTitle, done.failed.joinToString("\n") { "${it.name}：${it.reason}" })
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
                onGo = { run(s.text, s.plan) },
            )
            is Stage.Run -> RunScreen(s.plan, progress)
            is Stage.Done -> DoneScreen(s.plan, s.result, onClose)
            is Stage.Fail -> FailScreen(s.title, s.body, onRescan = { stage = Stage.Scan }, onClose = onClose)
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
        TopBar(stringResource(R.string.scan_title), R.drawable.ic_x, onClose, light = granted)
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
                textAlign = TextAlign.Center,
            )
            // 调试版：模拟器没有能对准屏幕的相机，从 adb 推进外部目录的 pair.png（截图）或 pair.txt 读
            if (context.applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE != 0) {
                Text(
                    "pair.png / pair.txt",
                    color = p.accText,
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

@Composable
private fun TopBar(title: String, icon: Int, onClick: () -> Unit, light: Boolean = false) {
    val p = kuai
    val fg = if (light) androidx.compose.ui.graphics.Color.White else p.fg
    val close = stringResource(R.string.close)
    Row(
        Modifier.fillMaxWidth().height(56.dp).padding(start = 4.dp, end = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Box(
            Modifier.size(48.dp).clip(CircleShape).clickable(onClick = onClick).semantics { contentDescription = close },
            contentAlignment = Alignment.Center,
        ) {
            Ico(icon, fg)
        }
        Text(title, color = fg, fontSize = 18.sp, fontWeight = FontWeight.SemiBold)
    }
}

@Composable
private fun Section(text: String) {
    Text(
        text,
        color = kuai.mute,
        fontSize = 13.sp,
        fontWeight = FontWeight.Medium,
        modifier = Modifier.padding(start = 20.dp, end = 20.dp, top = 18.dp, bottom = 8.dp),
    )
}

@Composable
private fun HostRow(host: PairHost, trailing: @Composable () -> Unit = {}) {
    val p = kuai
    Row(
        Modifier.fillMaxWidth().heightIn(min = 60.dp).padding(horizontal = 14.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Box(Modifier.size(36.dp).background(p.high, RoundedCornerShape(10.dp)), contentAlignment = Alignment.Center) {
            Ico(R.drawable.ic_server, p.mute, size = 20.dp)
        }
        Column(Modifier.weight(1f)) {
            Text(host.name, color = p.fg, fontSize = 16.sp)
            Text(host.account, color = p.mute, fontSize = 13.sp, fontFamily = FontFamily.Monospace)
        }
        trailing()
    }
}

@Composable
private fun Card(content: @Composable () -> Unit) {
    Column(
        Modifier
            .padding(horizontal = 16.dp)
            .fillMaxWidth()
            .clip(RoundedCornerShape(16.dp))
            .background(kuai.surf),
    ) { content() }
}

@Composable
private fun MainButton(text: String, primary: Boolean = true, onClick: () -> Unit) {
    val p = kuai
    Box(
        Modifier
            .fillMaxWidth()
            .height(52.dp)
            .clip(RoundedCornerShape(14.dp))
            .background(if (primary) Brush.verticalGradient(listOf(p.accHigh, p.accFill)) else SolidColor(p.surf))
            .clickable(onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Text(text, color = if (primary) p.onAcc else p.fg, fontSize = 16.sp, fontWeight = FontWeight.SemiBold)
    }
}

@Composable
private fun ConfirmScreen(plan: PairPlan, name: String, onName: (String) -> Unit, onBack: () -> Unit, onGo: () -> Unit) {
    val p = kuai
    Column(Modifier.fillMaxSize().statusBarsPadding().imePadding()) {
        TopBar(stringResource(R.string.add_host), R.drawable.ic_arrow_left, onBack)
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState())) {
            Section(stringResource(R.string.hosts_to_access))
            Card { plan.hosts.forEach { HostRow(it) } }
            plan.jump?.let {
                Section(stringResource(R.string.jump_host))
                Card { HostRow(it) }
            }
            Section(stringResource(R.string.phone_name))
            BasicTextField(
                value = name,
                onValueChange = { onName(it.take(40)) },
                singleLine = true,
                textStyle = TextStyle(color = p.fg, fontSize = 16.sp),
                cursorBrush = SolidColor(p.accText),
                modifier = Modifier
                    .padding(horizontal = 16.dp)
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(14.dp))
                    .background(p.surf)
                    .padding(horizontal = 16.dp, vertical = 15.dp),
            )
            Row(
                Modifier.padding(start = 20.dp, end = 20.dp, top = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Ico(R.drawable.ic_shield_alert, p.mute, size = 16.dp)
                Text(stringResource(R.string.host_key_checked), color = p.mute, fontSize = 13.sp)
            }
        }
        Box(Modifier.navigationBarsPadding().padding(16.dp)) {
            MainButton(stringResource(R.string.add), onClick = onGo)
        }
    }
}

@Composable
private fun RunScreen(plan: PairPlan, progress: Progress) {
    val p = kuai
    val code by progress.code.collectAsState()
    val steps by progress.steps.collectAsState()
    // 有一台在等电脑上允许、还没有一台登记好：显示确认码
    val waiting = steps.values.any { it is PairStep.Waiting } && steps.values.none { it is PairStep.Testing || it is PairStep.Done }
    BackHandler {}
    Column(Modifier.fillMaxSize().statusBarsPadding()) {
        Text(
            stringResource(R.string.pair_running),
            color = p.fg,
            fontSize = 18.sp,
            fontWeight = FontWeight.SemiBold,
            modifier = Modifier.padding(start = 20.dp, top = 16.dp, bottom = 8.dp),
        )
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState())) {
            if (waiting && code.isNotEmpty()) {
                Column(
                    Modifier.fillMaxWidth().padding(vertical = 20.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    Text(stringResource(R.string.confirm_code), color = p.mute, fontSize = 14.sp)
                    Spacer(Modifier.height(10.dp))
                    Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        code.forEach {
                            Box(
                                Modifier.size(54.dp, 64.dp).background(p.surf, RoundedCornerShape(12.dp)),
                                contentAlignment = Alignment.Center,
                            ) {
                                Text(it.toString(), color = p.fg, fontSize = 32.sp, fontWeight = FontWeight.SemiBold, fontFamily = FontFamily.Monospace)
                            }
                        }
                    }
                    Spacer(Modifier.height(12.dp))
                    Text(stringResource(R.string.confirm_on_computer), color = p.mute, fontSize = 14.sp)
                }
            }
            Card {
                plan.jump?.let { StepRow(it, steps[JUMP]) }
                plan.hosts.forEachIndexed { i, host -> StepRow(host, steps[i.toUInt()]) }
            }
        }
    }
}

@Composable
private fun StepRow(host: PairHost, step: PairStep?) {
    val p = kuai
    val text = when (step) {
        null, PairStep.Connecting -> stringResource(R.string.step_connecting)
        PairStep.Waiting -> stringResource(R.string.step_waiting)
        PairStep.Testing -> stringResource(R.string.step_testing)
        PairStep.Done -> stringResource(R.string.step_done)
        is PairStep.Failed -> step.reason
    }
    Row(
        Modifier.fillMaxWidth().heightIn(min = 60.dp).padding(horizontal = 14.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Box(Modifier.size(24.dp), contentAlignment = Alignment.Center) {
            when (step) {
                PairStep.Done -> Ico(R.drawable.ic_check, p.green, size = 20.dp)
                is PairStep.Failed -> Ico(R.drawable.ic_x, p.red, size = 20.dp)
                else -> Spinner(18.dp)
            }
        }
        Column(Modifier.weight(1f)) {
            Text(host.name, color = p.fg, fontSize = 16.sp)
            Text(text, color = if (step is PairStep.Failed) p.red else p.mute, fontSize = 13.sp)
        }
    }
}

@Composable
private fun DoneScreen(plan: PairPlan, result: PairResult, onClose: () -> Unit) {
    val p = kuai
    val partial = result.failed.isNotEmpty()
    Column(Modifier.fillMaxSize().statusBarsPadding()) {
        Column(
            Modifier.weight(1f).verticalScroll(rememberScrollState()).padding(top = 48.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Box(
                Modifier.clip(CircleShape).background((if (partial) p.wait else p.green).copy(alpha = 0.15f)).padding(16.dp),
            ) {
                Ico(if (partial) R.drawable.ic_triangle_alert else R.drawable.ic_check, if (partial) p.wait else p.green, size = 36.dp)
            }
            Spacer(Modifier.height(16.dp))
            Text(
                stringResource(R.string.pair_added, result.added.toInt()),
                color = p.fg,
                fontSize = 18.sp,
                fontWeight = FontWeight.SemiBold,
            )
            Spacer(Modifier.height(20.dp))
            val failed = result.failed.associate { it.name to it.reason }
            Card {
                plan.hosts.forEach { host ->
                    HostRow(host) {
                        if (failed.containsKey(host.name)) {
                            Ico(R.drawable.ic_x, p.red, size = 20.dp)
                        } else {
                            Ico(R.drawable.ic_check, p.green, size = 20.dp)
                        }
                    }
                }
            }
            result.failed.forEach {
                Text(
                    "${it.name}：${it.reason}",
                    color = p.mute,
                    fontSize = 13.sp,
                    modifier = Modifier.padding(start = 20.dp, end = 20.dp, top = 10.dp),
                )
            }
        }
        Box(Modifier.navigationBarsPadding().padding(16.dp)) {
            MainButton(stringResource(R.string.done), onClick = onClose)
        }
    }
}

@Composable
private fun FailScreen(title: String, body: String, onRescan: () -> Unit, onClose: () -> Unit) {
    Column(Modifier.fillMaxSize().statusBarsPadding()) {
        TopBar(stringResource(R.string.add_host), R.drawable.ic_x, onClose)
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState())) {
            Empty(icon = R.drawable.ic_circle_x, title = title, body = body, bad = true)
        }
        Column(
            Modifier.navigationBarsPadding().padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            MainButton(stringResource(R.string.rescan), onClick = onRescan)
            MainButton(stringResource(R.string.close), primary = false, onClick = onClose)
        }
    }
}
