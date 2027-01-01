package io.github.finmoor.kuai.ui

import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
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
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.Kuai
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.CommandOn
import io.github.finmoor.kuai.core.CommandPlace
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.FileRef
import io.github.finmoor.kuai.core.LinkTarget
import io.github.finmoor.kuai.core.PluginCommand
import io.github.finmoor.kuai.core.TermLink

// 插件带来的命令：各处菜单最下面一组，右边小字写是哪个插件的。点了收起菜单，交给主机上的插件做，做完照它回的办
// （PluginWork.kt）。

/** 主机上的插件放在 `place` 这一处的；插件装上、停用了跟着变。 */
@Composable
internal fun rememberCommands(core: Core, host: String, place: CommandPlace): List<PluginCommand> {
    val app = LocalContext.current.applicationContext as Kuai
    val places by app.board.places.collectAsState()
    return remember(host, place, places[host]?.turn) { core.commandsAt(host, place) }
}

/** 一组命令，没有的什么也不画。`sep`：上面画一条分隔线。`on`：点了的时候对着的是什么。 */
@Composable
internal fun CommandRows(commands: List<PluginCommand>, sep: Boolean = true, onDismiss: () -> Unit, on: () -> CommandOn) {
    val desk = LocalDesk.current ?: return
    if (commands.isEmpty()) return
    if (sep) MenuSep()
    val tint = kuai.mute
    commands.forEach { one ->
        MenuRow(0, one.name, lead = { PluginIcon(one.icon, "command", tint, 20.dp) }, trail = one.by) {
            onDismiss()
            desk.run(one.name) { desk.core.runCommand(desk.host, one, on()) }
        }
    }
}

/** 主机上的文件 `file` 的那一组；在压缩包里面的没有。 */
@Composable
internal fun FileCommands(nav: FileNav, file: FileRef, onDismiss: () -> Unit) {
    val commands = rememberCommands(nav.core, nav.host, CommandPlace.FILE)
    if (commands.isEmpty() || remember(file) { nav.core.inPack(nav.host, file) }) return
    CommandRows(commands, onDismiss = onDismiss) { CommandOn.File(file.full, 0u, nav.session) }
}

/** 一个仓库的菜单：只有插件的命令。 */
@Composable
internal fun RepoCommands(name: String, path: String, commands: List<PluginCommand>, onDismiss: () -> Unit) {
    Sheet(onDismiss, name) {
        CommandRows(commands, sep = false, onDismiss = onDismiss) { CommandOn.Repo(path) }
    }
}

/** 对话里点着的一条：编号，原文；`copies`：菜单里有「复制」（旁边已经有的不用）。`at`：自己说的话是几点说的（毫秒），
 *  写在菜单顶上；0 不写。 */
internal class Said(val item: String, val text: String, val copies: Boolean = true, val at: ULong = 0u)

/** 一条消息、回复的菜单：复制，下面是插件的命令。`session` 空着的（归档、定时任务的运行）没有命令。 */
@Composable
internal fun MessageSheet(core: Core, host: String, session: String, said: Said, onDismiss: () -> Unit) {
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    val commands = rememberCommands(core, host, CommandPlace.MESSAGE)
    Sheet(onDismiss) {
        if (said.at > 0uL) {
            Text(
                fullText(core, host, said.at / 1000u),
                color = kuai.mute,
                fontSize = 13.5.sp,
                lineHeight = 19.sp,
                modifier = Modifier.padding(start = EDGE, end = EDGE, top = 4.dp, bottom = 10.dp),
            )
        }
        if (said.copies) {
            MenuRow(R.drawable.ic_copy, stringResource(R.string.copy)) {
                copyText(clipboard, scope, said.text)
                onDismiss()
            }
        }
        if (session.isNotEmpty()) {
            CommandRows(commands, sep = said.copies, onDismiss = onDismiss) { CommandOn.Message(session, said.item) }
        }
    }
}

/** 终端、对话里长按的路径、网址或插件认的一段字：上面写它，下面「打开」「复制」，再下面是插件的命令。 */
@Composable
internal fun PressSheet(nav: FileNav, link: TermLink, onDismiss: () -> Unit) {
    val context = LocalContext.current
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    val rule = link.rule
    val local = remember(link) { link.url && isLoopback(link.text) }
    val commands = rememberCommands(nav.core, nav.host, if (link.url) CommandPlace.LINK else CommandPlace.FILE)
    // 路径：先看指到哪个文件，不在的、是目录的没有命令
    var file by remember(link) { mutableStateOf<FileRef?>(null) }
    LaunchedEffect(link, commands.isEmpty()) {
        if (link.url || rule != null || commands.isEmpty()) return@LaunchedEffect
        file = (call { nav.core.resolveText(nav.host, nav.place, link.text) }.getOrNull() as? LinkTarget.File)?.file
    }
    Sheet(onDismiss) {
        Text(
            link.text,
            color = kuai.mute,
            fontSize = 13.5.sp,
            lineHeight = 19.sp,
            fontFamily = FontFamily.Monospace,
            maxLines = 6,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.padding(start = EDGE, end = EDGE, top = 4.dp, bottom = 10.dp),
        )
        when {
            rule != null -> MenuRow(R.drawable.ic_external_link, stringResource(R.string.open), trail = rule.by) {
                onDismiss()
                nav.open(LinkTarget.Rule(rule))
            }
            link.url && !local -> MenuRow(R.drawable.ic_external_link, stringResource(R.string.open_in_browser)) {
                onDismiss()
                openUrl(context, link.text)
            }
            else -> MenuRow(if (local) R.drawable.ic_monitor else R.drawable.ic_file_text, stringResource(R.string.open)) {
                onDismiss()
                nav.openText(link.text)
            }
        }
        val copy = when {
            rule != null -> R.string.copy
            link.url -> R.string.copy_url
            else -> R.string.copy_path
        }
        MenuRow(R.drawable.ic_copy, stringResource(copy)) {
            copyText(clipboard, scope, link.text)
            onDismiss()
        }
        if (link.url && nav.session.isNotEmpty()) {
            CommandRows(commands, onDismiss = onDismiss) { CommandOn.Link(nav.session, link.text) }
        }
        file?.let { found ->
            CommandRows(commands, onDismiss = onDismiss) { CommandOn.File(found.full, link.line, nav.session) }
        }
    }
}
