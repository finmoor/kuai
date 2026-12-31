package io.github.finmoor.kuai.ui

import android.Manifest
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Matrix
import android.media.ExifInterface
import android.net.Uri
import android.os.CancellationSignal
import android.os.ParcelFileDescriptor
import android.provider.OpenableColumns
import android.provider.Settings
import android.webkit.MimeTypeMap
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.SnapshotStateList
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.ContextCompat
import androidx.core.content.FileProvider
import androidx.core.net.toUri
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.SendFile
import io.github.finmoor.kuai.core.SendSource
import io.github.finmoor.kuai.core.SendStop
import io.github.finmoor.kuai.front.ImageInput
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.withContext

// ---------- 选 ----------

/** 一次最多选这么多张图 */
private const val IMAGES_MAX = 9

/** 拍的照片放在缓存的这个目录里（FileProvider 照 res/xml/update_files.xml 给出去），读完就删 */
private const val SHOTS = "camera"

/**
 * 「+」（对话、终端、新建会话共用）：选拍照、图片、文件，给回打开这个菜单的函数。[onPicked] 收到选的，`images`：拍的、从相册
 * 选的；读完用 [forget] 删掉拍的那张。[onNote]：拍不了照的一句说明。
 */
@Composable
internal fun rememberAttach(onNote: (String) -> Unit, onPicked: (uris: List<Uri>, images: Boolean) -> Unit): () -> Unit {
    val context = LocalContext.current
    var choosing by remember { mutableStateOf(false) }
    var blocked by remember { mutableStateOf(false) }
    // 正在拍的那张：拍照时系统可能结束 Kuai，记着文件名，回来接得上
    var shot by rememberSaveable { mutableStateOf("") }
    val denied = stringResource(R.string.camera_needed)
    val missing = stringResource(R.string.camera_missing)
    val camera = rememberLauncherForActivityResult(ActivityResultContracts.TakePicture()) { taken ->
        // 没有相机应用的，报错以后系统还会再送来一次「取消」
        if (shot.isNotEmpty()) {
            val uri = shotUri(context, shot)
            shot = ""
            if (taken) onPicked(listOf(uri), true) else forget(context, uri)
        }
    }
    val shoot = {
        shot = "IMG_" + SimpleDateFormat("yyyyMMdd_HHmmss", Locale.US).format(Date()) + ".jpg"
        File(context.cacheDir, SHOTS).mkdirs()
        try {
            camera.launch(shotUri(context, shot))
        } catch (_: ActivityNotFoundException) {
            shot = ""
            onNote(missing)
        }
    }
    val permit = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { ok ->
        when {
            ok -> shoot()
            // 下次还能再问：说一句就行
            context.activity()?.shouldShowRequestPermissionRationale(Manifest.permission.CAMERA) == true -> onNote(denied)
            else -> blocked = true
        }
    }
    val gallery = rememberLauncherForActivityResult(ActivityResultContracts.PickMultipleVisualMedia(IMAGES_MAX)) {
        if (it.isNotEmpty()) onPicked(it, true)
    }
    val documents = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) {
        if (it.isNotEmpty()) onPicked(it, false)
    }
    // 上次没来得及删的（拍完 Kuai 被结束了，没回到这一页）
    LaunchedEffect(Unit) {
        withContext(Dispatchers.IO) {
            val old = System.currentTimeMillis() - 10 * 60_000
            File(context.cacheDir, SHOTS).listFiles()?.forEach { if (it.name != shot && it.lastModified() < old) it.delete() }
        }
    }
    if (choosing) {
        Sheet(onDismiss = { choosing = false }) {
            MenuRow(R.drawable.ic_camera, stringResource(R.string.send_camera)) {
                choosing = false
                // 清单里声明了相机权限的，不先授权拉起相机会出错
                val granted = ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED
                if (granted) shoot() else permit.launch(Manifest.permission.CAMERA)
            }
            MenuRow(R.drawable.ic_image, stringResource(R.string.send_images)) {
                choosing = false
                gallery.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly))
            }
            MenuRow(R.drawable.ic_file, stringResource(R.string.send_files)) {
                choosing = false
                documents.launch(arrayOf("*/*"))
            }
        }
    }
    if (blocked) {
        Confirm(denied, stringResource(R.string.camera_blocked), stringResource(R.string.update_perm_go), danger = false, onDismiss = { blocked = false }) {
            blocked = false
            context.startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, "package:${context.packageName}".toUri()))
        }
    }
    return { choosing = true }
}

private fun shotUri(context: Context, name: String): Uri =
    FileProvider.getUriForFile(context, "${context.packageName}.files", File(File(context.cacheDir, SHOTS), name))

/** 读完了：是刚拍的那张就删掉，别的不动。 */
internal fun forget(context: Context, uri: Uri) {
    if (uri.authority != "${context.packageName}.files" || uri.pathSegments.firstOrNull() != SHOTS) return
    File(File(context.cacheDir, SHOTS), uri.lastPathSegment ?: return).delete()
}

// ---------- 读 ----------

/** 一张图超过这么大就缩小（长边 2048）再发：手机拍的照片动辄几 MB，经 4G 传太慢 */
private const val IMAGE_SHRINK = 2 shl 20

/** 各家程序都认的图片格式；别的（手机相机常存的 HEIC 等）转成 JPEG 再发 */
private val PLAIN_IMAGES = setOf("image/jpeg", "image/png", "image/gif", "image/webp")

/** 读出来的一张图：要发的字节、格式，和原图的宽高（做预览时算缩小几倍）。 */
internal class ImageData(val bytes: ByteArray, val mime: String, val width: Int, val height: Int)

/** 读一张选好的图（对话、终端发图共用）：太大的、拍的时候横着竖着的、程序不认的格式转成 JPEG（长边不超过 2048，照拍摄方向摆正）；读不了的是 null。 */
internal fun readImage(context: Context, uri: Uri): ImageData? = runCatching {
    val resolver = context.contentResolver
    var bytes = resolver.openInputStream(uri)?.use { it.readBytes() } ?: return null
    var mime = resolver.getType(uri) ?: "image/png"
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
    if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null
    val turn = turnOf(bytes)
    if (bytes.size > IMAGE_SHRINK || mime !in PLAIN_IMAGES || turn != null) {
        var sample = 1
        while (maxOf(bounds.outWidth, bounds.outHeight) / sample > 2048) sample *= 2
        val decoded = BitmapFactory.decodeByteArray(bytes, 0, bytes.size, BitmapFactory.Options().apply { inSampleSize = sample }) ?: return null
        // 拍摄方向的标记程序不一定看，重新压一遍以后也没了：先照它转好，不然竖着拍的照片发过去是横的
        val bitmap = if (turn == null) decoded else Bitmap.createBitmap(decoded, 0, 0, decoded.width, decoded.height, turn, true)
        bytes = ByteArrayOutputStream().use { out ->
            bitmap.compress(Bitmap.CompressFormat.JPEG, 85, out)
            out.toByteArray()
        }
        mime = "image/jpeg"
    }
    ImageData(bytes, mime, bounds.outWidth, bounds.outHeight)
}.getOrNull()

/** 照原图里记的拍摄方向，转正要怎么转；本来就是正的是 null。 */
private fun turnOf(original: ByteArray): Matrix? {
    val orientation = runCatching {
        ExifInterface(ByteArrayInputStream(original)).getAttributeInt(ExifInterface.TAG_ORIENTATION, ExifInterface.ORIENTATION_NORMAL)
    }.getOrDefault(ExifInterface.ORIENTATION_NORMAL)
    val matrix = Matrix()
    when (orientation) {
        ExifInterface.ORIENTATION_ROTATE_90 -> matrix.postRotate(90f)
        ExifInterface.ORIENTATION_ROTATE_180 -> matrix.postRotate(180f)
        ExifInterface.ORIENTATION_ROTATE_270 -> matrix.postRotate(270f)
        ExifInterface.ORIENTATION_FLIP_HORIZONTAL -> matrix.postScale(-1f, 1f)
        ExifInterface.ORIENTATION_FLIP_VERTICAL -> matrix.postScale(1f, -1f)
        ExifInterface.ORIENTATION_TRANSPOSE -> {
            matrix.postRotate(90f)
            matrix.postScale(-1f, 1f)
        }
        ExifInterface.ORIENTATION_TRANSVERSE -> {
            matrix.postRotate(270f)
            matrix.postScale(-1f, 1f)
        }
        else -> return null
    }
    return matrix
}

/** 选的东西叫什么名字（相册、文件选择器给的显示名）；问不到是 null。 */
internal fun displayName(context: Context, uri: Uri): String? = runCatching {
    context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { cursor ->
        if (cursor.moveToFirst()) cursor.getString(0) else null
    }
}.getOrNull()?.takeIf { it.isNotBlank() }

/** 准备好要发的一个：名字，和转好的图片（[bytes]）或系统给的文件句柄（[file]，没交给核心的要自己关）。 */
internal class Staged(val name: String, val bytes: ByteArray?, val file: ParcelFileDescriptor?)

/** 准备好要发的一批，和有几个没读出来。 */
internal class StagedBatch(val files: List<Staged>, val unreadable: Int)

/**
 * 把选的东西准备成能交给核心去传的（往终端里发文件）。[images]：拍的、从相册选的图片，太大的、程序不认的格式
 * 照 [readImage] 转好，字节直接交过去；别的（文件选择器选的）只打开、不读，核心边读边传，多大的文件都
 * 不在手机上多存一份。拍的那张读完就删。在后台线程上调。
 */
internal fun stage(context: Context, uris: List<Uri>, images: Boolean): StagedBatch {
    val stamp = SimpleDateFormat("MMdd-HHmmss", Locale.US).format(Date())
    val files = uris.mapIndexedNotNull { index, uri ->
        runCatching {
            val image = if (images) readImage(context, uri) else null
            val file = if (image == null) context.contentResolver.openFileDescriptor(uri, "r") ?: return@runCatching null else null
            val mime = image?.mime ?: context.contentResolver.getType(uri)
            val fallback = (if (images) "image" else "file") + "-$stamp" + if (uris.size > 1) "-${index + 1}" else ""
            Staged(named(displayName(context, uri) ?: fallback, mime, converted = image != null), image?.bytes, file)
        }.getOrNull().also { forget(context, uri) }
    }
    return StagedBatch(files, uris.size - files.size)
}

/** 名字的扩展名和内容对上：没有扩展名的照格式补一个；转成了 JPEG 的（[converted]）换成 `.jpg`。 */
private fun named(name: String, mime: String?, converted: Boolean): String {
    val ext = name.substringAfterLast('.', "").lowercase()
    val stem = if (ext.isEmpty()) name else name.substringBeforeLast('.')
    if (converted && mime == "image/jpeg") {
        return if (ext == "jpg" || ext == "jpeg") name else "$stem.jpg"
    }
    if (ext.isNotEmpty()) return name
    val guessed = mime?.let { MimeTypeMap.getSingleton().getExtensionFromMimeType(it) }
    return if (guessed.isNullOrEmpty()) name else "$name.$guessed"
}

/** 输入框里选好、还没发的一个。 */
internal sealed interface Picked {
    /** 图片：发出去的字节、预览 */
    class Image(val input: ImageInput, val thumb: ImageBitmap) : Picked {
        /** 草稿里存成了哪个文件（只有 [Drafts] 动），没存的是空的 */
        var file = ""
    }

    /** 别的文件：发的时候才打开，先传到主机。[size]：多大，不知道是 null */
    class Doc(val uri: Uri, val name: String, val size: Long?) : Picked

    /** 草稿里存着、读不回来的：要重新选，或者去掉。[uri]：是文件的，下次再试 */
    class Lost(val name: String, val uri: Uri?) : Picked
}

/** 新建会话页上选好、没发出去的（对话的见 [Drafts]）：离开了再回来还在，只在内存里。只在主线程上动。 */
private val pendingPicked = HashMap<String, SnapshotStateList<Picked>>()

internal fun pickedOf(key: String): SnapshotStateList<Picked> = pendingPicked.getOrPut(key) { mutableStateListOf() }

/** 选的逐个读好，加进 [into]；读不了的告诉 [onNote] 是哪个。 */
internal suspend fun pickInto(into: MutableList<Picked>, context: Context, uris: List<Uri>, image: Boolean, onNote: (String) -> Unit) {
    for (uri in uris) {
        val one = withContext(Dispatchers.IO) { pick(context, uri, image) }
        if (one != null) {
            into.add(one)
        } else {
            val name = withContext(Dispatchers.IO) { displayName(context, uri) }.orEmpty()
            onNote(context.getString(R.string.attach_unreadable, name))
        }
    }
}

/** 文件选择器里选的，扩展名是这些的也当图片 */
private val IMAGE_EXTS = setOf("png", "jpg", "jpeg", "gif", "webp", "bmp", "heic")

/** 选的 [uri] 读成附件：[image] 或看着是图片的照图片读，读不成的当文件。图片读不了的是 null。在后台线程上调。 */
internal fun pick(context: Context, uri: Uri, image: Boolean): Picked? {
    val mime = runCatching { context.contentResolver.getType(uri) }.getOrNull()
    val name = displayName(context, uri) ?: uri.lastPathSegment.orEmpty().substringAfterLast('/').ifEmpty { "file" }
    if (image || mime?.startsWith("image/") == true || name.substringAfterLast('.', "").lowercase() in IMAGE_EXTS) {
        val read = thumbed(context, uri, name)
        forget(context, uri)
        if (read != null || image) return read
    }
    return Picked.Doc(uri, named(name, mime, converted = false), sizeOf(context, uri))
}

/** 读一张选好的图，做个预览；读不了的是 null。 */
private fun thumbed(context: Context, uri: Uri, name: String): Picked.Image? = runCatching {
    val image = readImage(context, uri) ?: return null
    val thumb = thumbOf(image.bytes) ?: return null
    Picked.Image(ImageInput(image.mime, image.bytes, named(name, image.mime, converted = image.mime == "image/jpeg")), thumb)
}.getOrNull()

/** 一张图（[readImage] 转过的）的预览；读不了的是 null。 */
internal fun thumbOf(bytes: ByteArray): ImageBitmap? = runCatching {
    // 转过的那张已经缩小过，照它现在的大小算预览缩几倍
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
    var sample = 1
    while (maxOf(bounds.outWidth, bounds.outHeight) / sample > 256) sample *= 2
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, BitmapFactory.Options().apply { inSampleSize = sample })?.asImageBitmap()
}.getOrNull()

/** 以前选的文件还在、还读得了。先只问名字：云端的文件一打开就要下载。 */
internal fun readable(context: Context, uri: Uri): Boolean =
    displayName(context, uri) != null || runCatching { context.contentResolver.openFileDescriptor(uri, "r")?.close() }.getOrNull() != null

private fun sizeOf(context: Context, uri: Uri): Long? = runCatching {
    context.contentResolver.query(uri, arrayOf(OpenableColumns.SIZE), null, null, null)?.use { cursor ->
        if (cursor.moveToFirst() && !cursor.isNull(0)) cursor.getLong(0) else null
    }
}.getOrNull()

// ---------- 发 ----------

/** 正在传的那一批：传到第几个（从 0 起）、它的名字、传了多少。`name` 为空是还在准备。 */
internal class Sending(val name: String, val index: Int, val count: Int, val sent: Long, val total: Long)

/**
 * 随一条话传的文件：传到哪了，和「取消」。`turn`：对话里第几次交出去的。[images]：排在前面传的图片（开成终端的
 * 才有，对话的随话发）。
 */
internal class Upload(val turn: UInt, private val docs: List<Picked.Doc>, images: List<Picked.Image> = emptyList()) {
    private val names = images.map { it.input.name } + docs.map { it.name }

    /** 有要传的 */
    val any = names.isNotEmpty()
    val now = MutableStateFlow(Sending("", 0, names.size, 0, 0))
    private val signal = CancellationSignal()
    private var stop: SendStop? = null

    /** 核心接手传了：取消经它。 */
    fun begun(stop: SendStop) {
        this.stop = stop
        if (signal.isCanceled) stop.stop()
    }

    fun cancel() {
        signal.cancel()
        stop?.stop()
    }

    /** 核心报来的进度（在 Rust 的线程上）；传完了是 false。 */
    fun progress(index: Int, sent: Long, total: Long): Boolean {
        val name = names.getOrNull(index) ?: return false
        now.value = Sending(name, index, names.size, sent, total)
        return true
    }

    /** 打开这几个文件交给核心（由它关）；取消了、有一个打不开的是 null，第二项是打不开的那个。在后台线程上调。 */
    fun open(context: Context): Pair<List<SendFile>?, String?> {
        val opened = ArrayList<ParcelFileDescriptor>()
        var broken: String? = null
        for (doc in docs) {
            // 云端的文件打开时要先下载，取消了马上停
            val file = runCatching { context.contentResolver.openFileDescriptor(doc.uri, "r", signal) }.getOrNull()
            if (file == null) broken = doc.name else opened.add(file)
            if (broken != null || signal.isCanceled) {
                opened.forEach { it.close() }
                return null to broken.takeUnless { signal.isCanceled }
            }
        }
        return docs.zip(opened) { doc, file -> SendFile(doc.name, SendSource.Fd(file.detachFd())) } to null
    }
}

/** 传到哪了，可以取消（对话、终端、新建会话共用）。 */
@Composable
internal fun SendingStrip(now: Sending, side: Dp = 20.dp, onStop: () -> Unit) = Strip(
    null,
    when {
        now.name.isEmpty() -> stringResource(R.string.send_preparing)
        now.count > 1 -> stringResource(R.string.send_uploading_n, now.name, now.index + 1, now.count, percent(now.sent, now.total))
        else -> stringResource(R.string.send_uploading, now.name, percent(now.sent, now.total))
    },
    spin = true,
    action = stringResource(R.string.cancel),
    side = side,
    onAction = onStop,
)

/** 传了百分之几（还不知道一共多少时是 0）。 */
private fun percent(sent: Long, total: Long): Int = if (total <= 0) 0 else (sent * 100 / total).toInt().coerceIn(0, 100)

/** 选好、还没发的排一行：图片是小图，文件是图标加名字；右上角去掉（[fixed]：正在发，不能去掉）。 */
@Composable
internal fun Attached(picked: MutableList<Picked>, fixed: Boolean = false) {
    val p = kuai
    val scroll = rememberScrollState()
    // 新加的在末尾：滚过去看得到
    var shown by remember { mutableIntStateOf(0) }
    LaunchedEffect(picked.size) {
        if (picked.size > shown) scroll.animateScrollTo(Int.MAX_VALUE)
        shown = picked.size
    }
    Row(
        Modifier.horizontalScroll(scroll).padding(start = 8.dp, end = 14.dp, top = 12.dp, bottom = 10.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        picked.forEachIndexed { index, one ->
            Box {
                when (one) {
                    is Picked.Image -> Image(
                        one.thumb,
                        contentDescription = null,
                        contentScale = ContentScale.Crop,
                        modifier = Modifier.size(56.dp).clip(RoundedCornerShape(12.dp)),
                    )
                    is Picked.Doc -> DocChip(fileIcon(one.name), one.name, one.size?.let { sizeText(it.toULong()) })
                    is Picked.Lost -> DocChip(R.drawable.ic_triangle_alert, one.name, stringResource(R.string.attach_again), bad = true)
                }
                if (!fixed) Box(
                    Modifier
                        .align(Alignment.TopEnd)
                        .offset(6.dp, (-6).dp)
                        .tap(stringResource(R.string.remove)) { picked.removeAt(index) }
                        .size(22.dp)
                        .background(p.f2, CircleShape),
                    contentAlignment = Alignment.Center,
                ) {
                    Ico(R.drawable.ic_x, p.fg, size = 13.dp)
                }
            }
        }
    }
}

@Composable
private fun DocChip(icon: Int, name: String, sub: String?, bad: Boolean = false) {
    val p = kuai
    Row(
        Modifier.heightIn(min = 56.dp).widthIn(max = 220.dp).background(p.hov, RoundedCornerShape(12.dp)).padding(start = 12.dp, end = 18.dp, top = 6.dp, bottom = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Ico(icon, if (bad) p.bad else p.icof, size = 20.dp)
        Column(Modifier.weight(1f, fill = false)) {
            Text(name, color = p.fg, fontSize = 14.5.sp, lineHeight = 20.sp, maxLines = 1, overflow = TextOverflow.MiddleEllipsis)
            if (sub != null) Text(sub, color = if (bad) p.bad else p.mute, fontSize = 12.5.sp, lineHeight = 17.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
    }
}
