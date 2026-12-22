package io.github.finmoor.kuai.ui

import android.content.Context
import android.content.Intent
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.selection.SelectionContainer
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
import kotlinx.coroutines.launch
import java.io.File

/** 导出一段对话，交给系统的分享面板：`term` 是会话的编号（归档的是 `archive:` 加编号），`format` 空着是 Markdown。 */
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
        SheetTitle(stringResource(R.string.export_chat))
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

/** 插件的命令回的一句话。 */
@Composable
internal fun NoteSheet(title: String, text: String, onDismiss: () -> Unit) {
    Sheet(onDismiss) {
        SheetTitle(title)
        SelectionContainer {
            Text(text, color = kuai.mute, fontSize = 15.sp, modifier = Modifier.padding(horizontal = 18.dp, vertical = 6.dp))
        }
    }
}

@Composable
private fun SheetTitle(text: String) {
    Text(text, color = kuai.fg, fontSize = 17.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(horizontal = 18.dp, vertical = 10.dp))
}
