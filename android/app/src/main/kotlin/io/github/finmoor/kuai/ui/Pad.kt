package io.github.finmoor.kuai.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.front.KeyView
import io.github.finmoor.kuai.front.ScreenView

// 对话里答不了的框：卡片里放终端的那一块画面，下面一排键照着按（同电脑版 fr-chat/src/chat/pad.rs）。

/** 输入框里一直垫着的一个字：删没了就是按了退格。 */
private const val BLANK = "\u200B"

/** 终端里那一块画面，点了弹出键盘，打的字照样写进终端。 */
@Composable
internal fun TermShot(screen: ScreenView, onKeys: (List<String>, String) -> Unit) {
    val p = kuai
    val focus = remember { FocusRequester() }
    val keyboard = LocalSoftwareKeyboardController.current
    var on by remember { mutableStateOf(false) }
    val rest = TextFieldValue(BLANK, TextRange(1))
    var field by remember { mutableStateOf(rest) }
    val shape = RoundedCornerShape(14.dp)
    val label = stringResource(R.string.term_screen)
    val open = {
        focus.requestFocus()
        keyboard?.show()
    }
    Box(
        Modifier
            .fillMaxWidth()
            .clip(shape)
            .background(p.bg)
            .border(1.dp, if (on) p.pri else p.line, shape)
            // 读屏念的是整块画面，点它一样能打字
            .semantics {
                contentDescription = label
                onClick { open(); true }
            }
            .pointerInput(Unit) { detectTapGestures { open() } },
    ) {
        BasicTextField(
            value = field,
            onValueChange = { now ->
                val typed = now.text.replace(BLANK, "")
                when {
                    now.text.isEmpty() -> onKeys(listOf("backspace"), "")
                    typed == " " -> onKeys(listOf("space"), "")
                    typed.length == 1 -> onKeys(listOf(typed), "")
                    typed.isNotEmpty() -> onKeys(emptyList(), typed)
                }
                field = rest
            },
            singleLine = true,
            // 组字、联想会攒着不给，一个一个字地要
            keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, keyboardType = KeyboardType.Password, imeAction = ImeAction.Go),
            keyboardActions = KeyboardActions(onGo = { onKeys(listOf("enter"), "") }),
            modifier = Modifier
                .align(Alignment.BottomStart)
                .size(1.dp)
                .alpha(0f)
                .focusRequester(focus)
                .onFocusChanged { on = it.isFocused },
        )
        Box(
            Modifier
                .heightIn(max = 240.dp)
                .verticalScroll(rememberScrollState())
                .horizontalScroll(rememberScrollState())
                .padding(horizontal = 14.dp, vertical = 11.dp),
        ) { ModScreen(screen.tree) }
    }
}

/** 画面下面的键：六个的三列，更多的四列。 */
@Composable
internal fun PadKeys(keys: List<KeyView>, enabled: Boolean, onKey: (String) -> Unit) {
    val p = kuai
    val across = if (keys.size <= 6) 3 else 4
    Column(Modifier.fillMaxWidth().padding(start = 18.dp, end = 18.dp, top = 12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        keys.chunked(across).forEach { row ->
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                row.forEach { key ->
                    Box(
                        Modifier
                            .weight(1f)
                            .height(42.dp)
                            .clip(RoundedCornerShape(13.dp))
                            .background(p.f2)
                            .tap(enabled = enabled, shape = RoundedCornerShape(13.dp)) { onKey(key.key) },
                        contentAlignment = Alignment.Center,
                    ) { Text(key.label, color = p.fg, fontSize = 15.sp, maxLines = 1) }
                }
                repeat(across - row.size) { Spacer(Modifier.weight(1f)) }
            }
        }
    }
}
