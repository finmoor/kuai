package io.github.finmoor.kuai.ui

import android.app.Activity
import android.app.KeyguardManager
import android.hardware.biometrics.BiometricManager
import android.hardware.biometrics.BiometricPrompt
import android.os.Build
import android.os.CancellationSignal
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.requiredSize
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.res.colorResource
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.Kuai
import io.github.finmoor.kuai.R

/** 系统身份验证的结果。 */
enum class Verified { OK, CANCELLED, NO_LOCK }

/**
 * 用系统的指纹、面容或锁屏密码验证一次（不另设密码）：返回的函数拉起验证，标题是参数，结果交给 [onResult]。
 * 此手机没设锁屏时是 [Verified.NO_LOCK]。Android 10 起用系统的身份验证对话框，更早的用确认锁屏密码的页面。
 */
@Composable
fun rememberVerify(app: Kuai, onResult: (Verified) -> Unit): (String) -> Unit {
    val context = LocalContext.current
    val result by rememberUpdatedState(onResult)
    val confirm = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) {
        app.verifying = false
        result(if (it.resultCode == Activity.RESULT_OK) Verified.OK else Verified.CANCELLED)
    }
    return remember(context) {
        { title: String ->
            val keyguard = context.getSystemService(KeyguardManager::class.java)
            if (keyguard == null || !keyguard.isDeviceSecure) {
                result(Verified.NO_LOCK)
            } else if (Build.VERSION.SDK_INT >= 29) {
                val builder = BiometricPrompt.Builder(context).setTitle(title)
                if (Build.VERSION.SDK_INT >= 30) {
                    builder.setAllowedAuthenticators(
                        BiometricManager.Authenticators.BIOMETRIC_WEAK or BiometricManager.Authenticators.DEVICE_CREDENTIAL,
                    )
                } else {
                    @Suppress("DEPRECATION")
                    builder.setDeviceCredentialAllowed(true)
                }
                app.verifying = true
                builder.build().authenticate(
                    CancellationSignal(),
                    context.mainExecutor,
                    object : BiometricPrompt.AuthenticationCallback() {
                        override fun onAuthenticationSucceeded(r: BiometricPrompt.AuthenticationResult?) {
                            app.verifying = false
                            result(Verified.OK)
                        }

                        override fun onAuthenticationError(code: Int, message: CharSequence?) {
                            app.verifying = false
                            result(if (code == BiometricPrompt.BIOMETRIC_ERROR_NO_DEVICE_CREDENTIAL) Verified.NO_LOCK else Verified.CANCELLED)
                        }
                    },
                )
            } else {
                @Suppress("DEPRECATION")
                val intent = keyguard.createConfirmDeviceCredentialIntent(title, null)
                if (intent == null) {
                    result(Verified.NO_LOCK)
                } else {
                    app.verifying = true
                    confirm.launch(intent)
                }
            }
        }
    }
}

/**
 * 锁定画面：Kuai 的标志、「Kuai 已锁定」、「解锁」。盖住下面的页面（页面照常留着），按返回回到桌面。此手机的锁屏
 * 被关掉了的没法验证，直接解开并关掉「打开时验证身份」。
 */
@Composable
fun LockScreen(app: Kuai) {
    val p = kuai
    val activity = LocalContext.current as? Activity
    val focus = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    // 下面页面的输入框不留着焦点、输入法收起
    LaunchedEffect(Unit) {
        focus.clearFocus(force = true)
        keyboard?.hide()
    }
    val verify = rememberVerify(app) {
        when (it) {
            Verified.OK -> app.unlock()
            Verified.NO_LOCK -> app.setLock(false)
            Verified.CANCELLED -> {}
        }
    }
    val title = stringResource(R.string.unlock_title)
    BackHandler { activity?.moveTaskToBack(true) }
    Column(
        Modifier
            .fillMaxSize()
            .background(p.bg)
            // 点不到下面的页面
            .clickable(interactionSource = remember { MutableInteractionSource() }, indication = null) {},
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.Center,
    ) {
        Box(
            Modifier
                .size(72.dp)
                .clip(RoundedCornerShape(18.dp))
                .background(colorResource(R.color.ic_launcher_background)),
            contentAlignment = Alignment.Center,
        ) {
            // 自适应图标的前景是 108 格、中间 72 格可见：放大到让可见的部分填满
            Image(painterResource(R.mipmap.ic_launcher_foreground), contentDescription = null, modifier = Modifier.requiredSize(108.dp))
        }
        Text(
            stringResource(R.string.locked_title),
            color = p.fg,
            fontSize = 18.sp,
            fontWeight = FontWeight.SemiBold,
            modifier = Modifier.padding(top = 14.dp, bottom = 28.dp),
        )
        val shape = RoundedCornerShape(14.dp)
        Row(
            Modifier
                .height(46.dp)
                .shadow(6.dp, shape, ambientColor = p.accGlow, spotColor = p.accGlow)
                .clip(shape)
                .background(Brush.verticalGradient(listOf(p.accHigh, p.accFill)))
                .clickable { verify(title) }
                .padding(horizontal = 22.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Ico(R.drawable.ic_fingerprint_pattern, p.onAcc, size = 20.dp)
            Text(stringResource(R.string.unlock), color = p.onAcc, fontSize = 15.sp, fontWeight = FontWeight.SemiBold)
        }
    }
}

/** 正看着运行中的会话（[active]）：开着「保持亮屏」时屏幕不自动关闭。 */
@Composable
fun KeepAwake(active: Boolean) {
    val app = LocalContext.current.applicationContext as Kuai
    DisposableEffect(active) {
        if (active) app.watch(true)
        onDispose { if (active) app.watch(false) }
    }
}
