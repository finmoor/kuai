package io.github.finmoor.kuai.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.TokenListener
import io.github.finmoor.kuai.core.TokenMenu
import io.github.finmoor.kuai.front.CommandView
import io.github.finmoor.kuai.front.TokenItem
import io.github.finmoor.kuai.front.TokenKind
import io.github.finmoor.kuai.front.TokenSection
import kotlinx.coroutines.flow.MutableStateFlow

// 输入框里打 `/`、`$`、`@` 弹的候选（同网页的 tokenMenu.tsx）：命令、技能、文件，下面接插件的。点一条换进去，返回键只收起。

/** 核心推来的候选（在 Rust 的线程上写）。 */
private class TokenFeed : TokenListener {
    val menu = MutableStateFlow<TokenMenu?>(null)

    override fun changed(menu: TokenMenu?) {
        this.menu.value = menu
    }
}

/** 一个输入框：光标在哪、弹着什么。字由外面拿着，别处也会换（发出去了、插件接了一段）。 */
@Stable
internal class Typing(core: Core, host: String, session: String) {
    private val feed = TokenFeed()
    private val tokens = core.openTokens(host, session, feed)
    private var field by mutableStateOf(TextFieldValue(""))
    val menu get() = feed.menu

    /** 字是 `text` 的样子：在别处换过的，光标在最后。 */
    fun value(text: String): TextFieldValue = if (field.text == text) field else TextFieldValue(text, TextRange(text.length))

    fun set(value: TextFieldValue) {
        field = value
    }

    fun typed(value: TextFieldValue, dir: String, own: List<CommandView>, asking: Boolean) {
        val before = if (value.selection.collapsed) value.text.take(value.selection.start) else ""
        tokens.typed(before, dir, own, asking)
    }

    /** 把 `item` 换进去，后面空一格：回新的字；菜单跟不上刚打的字时不换。 */
    fun take(menu: TokenMenu, item: TokenItem, text: String): String? {
        val now = value(text)
        val (start, end) = menu.start.toInt() to now.selection.end
        if (start >= end || now.text[start] !in "/$@／＠") return null
        val insert = item.insert + " "
        val next = now.text.replaceRange(start, end, insert)
        field = TextFieldValue(next, TextRange(start + insert.length))
        return next
    }

    fun dismiss() = tokens.dismiss()

    fun close() = tokens.close()
}

/** 字是 `text` 的输入框。`session` 空着的是新建会话页，找文件照 `dir`；`own`：程序自己的命令、技能；`asking`：
 * 等着回答确认、提问；`on` 不是时不弹。 */
@Composable
internal fun rememberTyping(
    core: Core,
    host: String,
    session: String,
    text: String,
    own: List<CommandView>,
    dir: String = "",
    asking: Boolean = false,
    on: Boolean = true,
): Typing {
    val typing = remember(host, session) { Typing(core, host, session) }
    DisposableEffect(typing) { onDispose { typing.close() } }
    val value = typing.value(text)
    LaunchedEffect(typing, value.text, value.selection, own, dir, asking, on) {
        typing.typed(if (on) value else TextFieldValue(""), dir, own, asking)
    }
    return typing
}

/** 弹着的候选：放在输入框上面（对话）或下面（新建会话），放不下的往下滑。 */
@Composable
internal fun TokenMenuView(menu: TokenMenu, modifier: Modifier = Modifier, onPick: (TokenItem) -> Unit) {
    val p = kuai
    val shape = RoundedCornerShape(22.dp)
    val list = rememberLazyListState()
    // 横屏打着字只剩一行高：分组的标题让给候选
    val tight = headerHidden()
    LaunchedEffect(menu.sections) { list.scrollToItem(0) }
    LazyColumn(
        state = list,
        contentPadding = PaddingValues(vertical = if (tight) 0.dp else 6.dp),
        modifier = modifier.fillMaxWidth().heightIn(max = 280.dp).clip(shape).background(p.pop).border(1.dp, p.line, shape),
    ) {
        if (menu.sections.isEmpty()) {
            if (!tight) item { SectionHead(TokenSection(stringResource(R.string.files_group), "", "", "", emptyList())) }
            item {
                Text(
                    stringResource(if (menu.searching) R.string.finding else R.string.no_match),
                    color = p.mute,
                    fontSize = 15.sp,
                    modifier = Modifier.padding(start = 18.dp, end = 18.dp, top = 6.dp, bottom = 12.dp),
                )
            }
        }
        menu.sections.forEach { section ->
            if (!tight) item { SectionHead(section) }
            items(section.items) { one -> TokenLine(one, menu.kind) { onPick(one) } }
        }
    }
}

@Composable
private fun SectionHead(section: TokenSection) {
    val p = kuai
    Row(
        Modifier.fillMaxWidth().padding(start = 18.dp, end = 18.dp, top = 10.dp, bottom = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (section.plugin.isNotEmpty()) PluginIcon(section.icon, "mention", p.mute, 14.dp)
        Text(section.title, color = p.mute, fontSize = 14.sp, fontWeight = FontWeight.Medium, maxLines = 1)
        if (section.by.isNotEmpty()) {
            Text(section.by, color = p.dim, fontSize = 14.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
    }
}

@Composable
private fun TokenLine(item: TokenItem, kind: TokenKind, onClick: () -> Unit) {
    val p = kuai
    Row(
        Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable(onClick = onClick).padding(horizontal = 18.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Column(Modifier.weight(1f)) {
            Text(
                item.label,
                color = p.fg,
                fontSize = if (item.plain) 16.sp else 14.5.sp,
                fontFamily = if (item.plain) null else FontFamily.Monospace,
                maxLines = 1,
                // 长路径留着文件名
                overflow = if (kind == TokenKind.FILE && !item.plain) TextOverflow.StartEllipsis else TextOverflow.Ellipsis,
            )
            if (item.detail.isNotEmpty()) {
                Text(item.detail, color = p.mute, fontSize = 13.5.sp, lineHeight = 19.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        if (item.trail.isNotEmpty()) Text(item.trail, color = p.mute, fontSize = 13.5.sp, maxLines = 1)
    }
}
