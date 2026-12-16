package io.github.finmoor.kuai.ui

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Matrix
import android.media.ExifInterface
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.OpenableColumns
import android.webkit.MimeTypeMap
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

/** 一张图超过这么大就缩小（长边 2048）再发：手机拍的照片动辄几 MB，经 4G 传太慢 */
private const val IMAGE_SHRINK = 2 shl 20

/** 各家程序都认的图片格式；别的（手机相机常存的 HEIC 等）转成 JPEG 再发 */
private val PLAIN_IMAGES = setOf("image/jpeg", "image/png", "image/gif", "image/webp")

/** 读出来的一张图：要发的字节、格式，和原图的宽高（做预览时算缩小几倍）。 */
internal class ImageData(val bytes: ByteArray, val mime: String, val width: Int, val height: Int)

/** 读一张选好的图（对话、终端发图共用）：太大的、程序不认的格式转成 JPEG（长边不超过 2048，照拍摄方向摆正）；读不了的是 null。 */
internal fun readImage(context: Context, uri: Uri): ImageData? = runCatching {
    val resolver = context.contentResolver
    var bytes = resolver.openInputStream(uri)?.use { it.readBytes() } ?: return null
    var mime = resolver.getType(uri) ?: "image/png"
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
    if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null
    if (bytes.size > IMAGE_SHRINK || mime !in PLAIN_IMAGES) {
        var sample = 1
        while (maxOf(bounds.outWidth, bounds.outHeight) / sample > 2048) sample *= 2
        val decoded = BitmapFactory.decodeByteArray(bytes, 0, bytes.size, BitmapFactory.Options().apply { inSampleSize = sample }) ?: return null
        // 重新压一遍以后拍摄方向的标记就没了：先照它转好，不然竖着拍的照片发过去是横的
        val bitmap = upright(decoded, bytes)
        bytes = ByteArrayOutputStream().use { out ->
            bitmap.compress(Bitmap.CompressFormat.JPEG, 85, out)
            out.toByteArray()
        }
        mime = "image/jpeg"
    }
    ImageData(bytes, mime, bounds.outWidth, bounds.outHeight)
}.getOrNull()

/** 照原图里记的拍摄方向把图转正。 */
private fun upright(bitmap: Bitmap, original: ByteArray): Bitmap {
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
        else -> return bitmap
    }
    return Bitmap.createBitmap(bitmap, 0, 0, bitmap.width, bitmap.height, matrix, true)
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
 * 把选的东西准备成能交给核心去传的（往终端里发文件）。[images]：从相册选的图片，太大的、程序不认的格式
 * 照 [readImage] 转好，字节直接交过去；别的（文件选择器选的）只打开、不读，核心边读边传，多大的文件都
 * 不在手机上多存一份。在后台线程上调。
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
        }.getOrNull()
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
