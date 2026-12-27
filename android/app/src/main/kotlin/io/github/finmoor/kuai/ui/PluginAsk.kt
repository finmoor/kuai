package io.github.finmoor.kuai.ui

import android.view.WindowManager
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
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
import androidx.compose.runtime.CompositionLocalProvider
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
    fun cancel() {
        runCatching { core.answerForm(form.id, null) }
    }
    fun send() {
        runCatching { core.answerForm(form.id, typed) }.onFailure { bad = it.reason() }
    }
    // 横屏上弹出键盘只剩一百来点高：按钮跟着内容滚，不占地方
    val low = isLandscape()
    val foot = @Composable {
        bad?.let {
            ErrorLine(it)
        }
        Btns {
            Btn(stringResource(R.string.cancel), Modifier.weight(1f)) { cancel() }
            Btn(form.confirm, Modifier.weight(1f), Kind.MAIN) { send() }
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
        CompositionLocalProvider(LocalRaised provides true) { Box(Modifier.fillMaxSize().statusBarsPadding(), contentAlignment = Alignment.BottomCenter) {
            Column(
                Modifier
                    .wide()
                    .windowInsetsPadding(WindowInsets.navigationBars.union(WindowInsets.ime))
                    .padding(8.dp)
                    .clip(RoundedCornerShape(32.dp))
                    .background(p.pop)
                    .padding(top = 22.dp, bottom = 20.dp),
            ) {
                Column(Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState())) {
                    Column(Modifier.padding(horizontal = EDGE)) {
                        Text(form.title, color = p.fg, fontSize = 20.sp, lineHeight = 28.sp, fontWeight = FontWeight.SemiBold)
                        if (form.who.isNotEmpty()) Text(form.who, color = p.mute, fontSize = 14.sp, modifier = Modifier.padding(top = 3.dp))
                        if (form.text.isNotEmpty()) {
                            Text(form.text, color = p.mute, fontSize = 15.5.sp, lineHeight = 25.sp, modifier = Modifier.padding(top = 12.dp))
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
        } }
    }
}
