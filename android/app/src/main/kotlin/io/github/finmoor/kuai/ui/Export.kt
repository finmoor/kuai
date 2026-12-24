package io.github.finmoor.kuai.ui

import android.content.Context
import android.content.Intent
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.FileProvider
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.ExportFormat
import io.github.finmoor.kuai.core.mimeOf
import java.io.File
import kotlinx.coroutines.launch

/** 导出一段对话，交给系统的分享面板：`term` 是会话的编号（归档的是 `archive:` 加编号，任务的一次运行是 `run:` 加编号），`format` 空着是 Markdown。 */
internal suspend fun shareChat(context: Context, core: Core, host: String, term: String, format: String = ""): Result<Unit> = call {
    val done = core.exportChat(host, term, format)
    val dir = File(context.cacheDir, "share")
    dir.deleteRecursively()
    dir.mkdirs()
    File(dir, File(done.name).name.ifEmpty { "chat.md" }).apply { writeText(done.text) }
}.mapCatching { file ->
    val uri = FileProvider.getUriForFile(context, "${context.packageName}.files", file)
    val send = Intent(Intent.ACTION_SEND)
        .setType(mimeOf(file.name))
        .putExtra(Intent.EXTRA_STREAM, uri)
        .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
    context.startActivity(Intent.createChooser(send, null))
}

/** 导出成哪种格式（长按「导出对话」）：选一种就导出、分享。 */
@Composable
internal fun ExportSheet(core: Core, host: String, term: String, onDismiss: () -> Unit) {
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    var formats by remember { mutableStateOf<List<ExportFormat>>(emptyList()) }
    var busy by remember { mutableStateOf<String?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(host) { call { core.exportFormats(host) }.fold({ formats = it }, { error = it.reason() }) }
    Sheet(onDismiss) {
        MenuTitle(stringResource(R.string.export_chat))
        formats.forEach { format ->
            MenuRow(R.drawable.ic_file, format.label, busy = busy == format.id) {
                if (busy != null) return@MenuRow
                busy = format.id
                error = null
                scope.launch {
                    shareChat(context, core, host, term, format.id).fold({ onDismiss() }, { error = it.reason() })
                    busy = null
                }
            }
        }
        ErrorLine(error)
    }
}

/** 只看的对话（归档的、任务的一次运行）的「⋯」：在此对话中搜索，导出对话（`exports`：读得出的才有；长按选格式）。 */
@Composable
internal fun RecordMenu(core: Core, host: String, term: String, find: ChatFind, exports: Boolean = true, onDismiss: () -> Unit) {
    var formats by remember { mutableStateOf(false) }
    if (formats) return ExportSheet(core, host, term, onDismiss)
    var error by remember { mutableStateOf<String?>(null) }
    Sheet(onDismiss) {
        FindRow(find, onDismiss)
        if (exports) ExportRow(core, host, term, onDismiss, onFormats = { formats = true }) { error = it }
        ErrorLine(error)
    }
}

/** 「在此对话中搜索」：看着对话时才有（同网页）。 */
@Composable
internal fun FindRow(find: ChatFind?, onDismiss: () -> Unit) {
    if (find?.ready != true) return
    MenuRow(R.drawable.ic_search, stringResource(R.string.find_in_chat)) {
        onDismiss()
        find.show()
    }
}

/** 「导出对话」：导出成 Markdown 分享出去，长按选格式（`onFormats`）。 */
@Composable
internal fun ExportRow(core: Core, host: String, term: String, onDismiss: () -> Unit, onFormats: () -> Unit, onError: (String?) -> Unit) {
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    var busy by remember { mutableStateOf(false) }
    MenuRow(R.drawable.ic_share_2, stringResource(R.string.export_chat), busy = busy, onLong = { if (!busy) onFormats() }) {
        if (busy) return@MenuRow
        busy = true
        onError(null)
        scope.launch {
            shareChat(context, core, host, term).fold({ onDismiss() }, { onError(it.reason()) })
            busy = false
        }
    }
}

@Composable
internal fun MenuTitle(text: String) {
    Text(text, color = kuai.fg, fontSize = 17.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(horizontal = 18.dp, vertical = 10.dp))
}
