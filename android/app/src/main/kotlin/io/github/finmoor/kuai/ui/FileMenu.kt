package io.github.finmoor.kuai.ui

import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.FileRef
import io.github.finmoor.kuai.core.OpenedView
import kotlinx.coroutines.launch

/** 长按一个文件（目录、当目录打开的 `pack`）：打开、换由谁打开、分享、复制路径，插件的命令。 */
@Composable
internal fun FileSheet(nav: FileNav, file: FileRef, dir: Boolean, pack: Boolean, onOpen: () -> Unit, onDismiss: () -> Unit) {
    val clipboard = LocalClipboard.current
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val by = remember(file) { nav.core.openedBy(nav.host, file.path) }
    var opening by remember { mutableStateOf(false) }
    var sharing by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    if (opening) return OpenerSheet(nav, by, onDismiss)
    Sheet(onDismiss, baseName(file.path)) {
        PathLine(parentOf(file.path))
        MenuRow(if (dir || pack) R.drawable.ic_folder_open else R.drawable.ic_file_text, stringResource(R.string.open), onClick = onOpen)
        if (!dir && by.choices.size > 1) OpenerRow(by) { opening = true }
        if (!dir) {
            MenuRow(R.drawable.ic_share_2, stringResource(if (sharing) R.string.sharing else R.string.share), busy = sharing) {
                if (sharing) return@MenuRow
                sharing = true
                scope.launch {
                    shareFile(context, nav.core, nav.host, file).fold({ onDismiss() }, { error = it.reason() })
                    sharing = false
                }
            }
        }
        MenuRow(R.drawable.ic_copy, stringResource(R.string.copy_path)) {
            copyText(clipboard, scope, file.full)
            onDismiss()
        }
        if (!dir) FileCommands(nav, file, onDismiss)
        ErrorLine(error)
    }
}

/** 弹层标题下面的路径；空的不画。 */
@Composable
internal fun PathLine(path: String) {
    if (path.isEmpty()) return
    Text(
        path,
        color = kuai.mute,
        fontSize = 13.sp,
        lineHeight = 19.sp,
        fontFamily = FontFamily.Monospace,
        modifier = Modifier.padding(start = EDGE, end = EDGE, bottom = 8.dp),
    )
}

/** 「打开方式」：右边写现在由哪个。 */
@Composable
internal fun OpenerRow(by: OpenedView, onClick: () -> Unit) =
    MenuRow(R.drawable.ic_plug, stringResource(R.string.open_with), trail = by.choices.firstOrNull { it.key == by.key }?.label.orEmpty(), onClick = onClick)

/** 这种后缀的文件换由哪个插件打开：记在主机上，各端都照它。 */
@Composable
internal fun OpenerSheet(nav: FileNav, by: OpenedView, onDismiss: () -> Unit) {
    val scope = rememberCoroutineScope()
    var error by remember { mutableStateOf<String?>(null) }
    PickSheet(stringResource(R.string.open_with_for, "." + by.extension), onDismiss) {
        by.choices.forEach { one ->
            PickLine(one.label, one.key == by.key) {
                scope.launch {
                    call { nav.core.setOpener(nav.host, by.extension, one.key) }.fold({ onDismiss() }, { error = it.reason() })
                }
            }
        }
        ErrorLine(error)
    }
}
