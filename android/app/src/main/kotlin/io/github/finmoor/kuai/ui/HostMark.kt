package io.github.finmoor.kuai.ui

import androidx.annotation.DrawableRes
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.Dp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.HostView

private class Mark(@DrawableRes val icon: Int, back: Long, val tint: Color = Color.White) {
    val back = Color(back)
}

/** 系统标志和它自己的颜色，名字是 `fr_front::os` 认出来的。 */
private val MARKS = mapOf(
    "windows" to Mark(R.drawable.os_windows, 0xFF0A74D1),
    "apple" to Mark(R.drawable.os_apple, 0xFF6D6D72),
    "linux" to Mark(R.drawable.os_linux, 0xFFF2C230, Color(0xFF1C1B19)),
    "ubuntu" to Mark(R.drawable.os_ubuntu, 0xFFE2521D),
    "debian" to Mark(R.drawable.os_debian, 0xFFC21C4A),
    "fedora" to Mark(R.drawable.os_fedora, 0xFF2F6CB0),
    "arch" to Mark(R.drawable.os_arch, 0xFF1486C4),
    "alpine" to Mark(R.drawable.os_alpine, 0xFF14607F),
    "centos" to Mark(R.drawable.os_centos, 0xFF6A3D9A),
    "rocky" to Mark(R.drawable.os_rocky, 0xFF0B8F63),
    "alma" to Mark(R.drawable.os_alma, 0xFF2A5DB0),
    "suse" to Mark(R.drawable.os_suse, 0xFF4B8F1F),
    "raspberry" to Mark(R.drawable.os_raspberry, 0xFFB01846),
    "redhat" to Mark(R.drawable.os_redhat, 0xFFD61F1F),
    "nixos" to Mark(R.drawable.os_nixos, 0xFF4767B2),
    "kali" to Mark(R.drawable.os_kali, 0xFF4C6F87),
    "mint" to Mark(R.drawable.os_mint, 0xFF4B8F4A),
)

/** 主机的标志：一块圆角的底，它的系统标志在上面；不知道是什么系统的是灰底和接入方式的图标。`off`：连不上，淡一些。 */
@Composable
internal fun HostMark(host: HostView, size: Dp, modifier: Modifier = Modifier, off: Boolean = false) {
    val mark = MARKS[host.os.mark]
    Box(
        modifier
            .size(size)
            .alpha(if (off) 0.55f else 1f)
            .background(mark?.back ?: kuai.rail, RoundedCornerShape(size * 0.3f)),
        contentAlignment = Alignment.Center,
    ) {
        if (mark != null) Ico(mark.icon, mark.tint, size * 0.55f) else HostIcon(host, kuai.mute, size * 0.5f)
    }
}
