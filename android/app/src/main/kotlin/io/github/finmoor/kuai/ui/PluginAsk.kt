package io.github.finmoor.kuai.ui

import android.view.WindowManager
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.DialogWindowProvider
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.FormView

/**
 * 插件做到一半要人填的：从底下弹出来，写明是哪个插件在问。返回键、「取消」都是不填；点外面不关，填了一半的不丢。
 * 答了以后换下一张、收起来由核心推来（引起提问的那件事结束了也收起）。
 */
@Composable
internal fun PluginAskSheet(core: Core, form: FormView) {
    val p = kuai
    var typed by remember { mutableStateOf(form.typed) }
    var errors by remember { mutableStateOf(form.errors) }
    var bad by remember { mutableStateOf<String?>(null) }
    val cancel = { runCatching { core.answerForm(form.id, null) } }
    val send = {
        runCatching { core.answerForm(form.id, typed) }.onFailure { bad = it.reason() }
    }
    // 横屏上弹出键盘只剩一百来点高：按钮跟着内容滚，不占地方
    val low = isLandscape()
    val foot = @Composable {
        bad?.let {
            Text(it, color = p.red, fontSize = 13.sp, lineHeight = 19.sp, modifier = Modifier.padding(start = 18.dp, end = 18.dp, top = 12.dp))
        }
        Row(Modifier.padding(start = 18.dp, end = 18.dp, top = 18.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Box(Modifier.weight(1f)) { SecondaryButton(stringResource(R.string.cancel)) { cancel() } }
            Box(Modifier.weight(1f)) { AccentButton(form.confirm) { send() } }
        }
    }
    Dialog(
        { cancel() },
        DialogProperties(dismissOnClickOutside = false, usePlatformDefaultWidth = false, decorFitsSystemWindows = false),
    ) {
        val view = LocalView.current
        LaunchedEffect(view) {
            // 弹出键盘时自己让开，窗口不跟着挪
            (view.parent as? DialogWindowProvider)?.window?.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_NOTHING)
        }
        Box(Modifier.fillMaxSize().statusBarsPadding(), contentAlignment = Alignment.BottomCenter) {
            Column(
                Modifier
                    .wide()
                    .clip(RoundedCornerShape(topStart = 24.dp, topEnd = 24.dp))
                    .background(p.bg)
                    .windowInsetsPadding(WindowInsets.navigationBars.union(WindowInsets.ime))
                    .padding(top = 20.dp, bottom = 16.dp),
            ) {
                Column(Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState())) {
                    Column(Modifier.padding(horizontal = 18.dp)) {
                        Text(form.title, color = p.fg, fontSize = 18.sp, lineHeight = 24.sp, fontWeight = FontWeight.SemiBold)
                        Text(form.who, color = p.mute, fontSize = 13.sp, modifier = Modifier.padding(top = 3.dp))
                        if (form.text.isNotEmpty()) {
                            Text(form.text, color = p.mute, fontSize = 15.sp, lineHeight = 22.sp, modifier = Modifier.padding(top = 12.dp))
                        }
                        if (form.cells.isNotEmpty()) {
                            PluginForm(form.cells, typed, errors) { next ->
                                // 改过的那几格，上次说的不对就不作数了
                                errors = errors.filterKeys { next[it] == typed[it] }
                                typed = next
                                bad = null
                            }
                        }
                    }
                    if (low) foot()
                }
                if (!low) foot()
            }
        }
    }
}
