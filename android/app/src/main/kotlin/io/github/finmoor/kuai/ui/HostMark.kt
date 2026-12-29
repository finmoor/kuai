package io.github.finmoor.kuai.ui

import androidx.annotation.DrawableRes
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.HostView
import io.github.finmoor.kuai.core.osMarks
import io.github.finmoor.kuai.front.HostLook
import io.github.finmoor.kuai.front.HostWay

/** 各系统标志的图，名字是 `fr_front::os` 的编号。 */
private val ICONS = mapOf(
    "windows" to R.drawable.os_windows,
    "apple" to R.drawable.os_apple,
    "linux" to R.drawable.os_linux,
    "ubuntu" to R.drawable.os_ubuntu,
    "debian" to R.drawable.os_debian,
    "fedora" to R.drawable.os_fedora,
    "arch" to R.drawable.os_arch,
    "alpine" to R.drawable.os_alpine,
    "centos" to R.drawable.os_centos,
    "rocky" to R.drawable.os_rocky,
    "alma" to R.drawable.os_alma,
    "suse" to R.drawable.os_suse,
    "raspberry" to R.drawable.os_raspberry,
    "redhat" to R.drawable.os_redhat,
    "nixos" to R.drawable.os_nixos,
    "kali" to R.drawable.os_kali,
    "mint" to R.drawable.os_mint,
    "openwrt" to R.drawable.os_openwrt,
    "freebsd" to R.drawable.os_freebsd,
)

private class Mark(@DrawableRes val icon: Int, val back: Color, val tint: Color)

/** 图加上它自己的颜色（颜色三端一样，在核心里）。 */
private val MARKS by lazy {
    osMarks().mapNotNull { one ->
        ICONS[one.id]?.let { one.id to Mark(it, Color(0xFF000000 or one.back.toLong()), Color(0xFF000000 or one.tint.toLong())) }
    }.toMap()
}

/** 主机的标志：一块圆角的底，它的系统标志在上面；不知道是什么系统的是灰底和接入方式的图标。`off`：连不上，淡一些。 */
@Composable
internal fun HostMark(host: HostView, size: Dp, modifier: Modifier = Modifier, off: Boolean = false) =
    OsBox(host.os.mark, size, modifier, off) { HostIcon(host, kuai.mute, size * 0.5f) }

/** 「远程」页主机的标志：不知道是什么系统的画连接方式的图标。 */
@Composable
internal fun HostMark(look: HostLook, way: HostWay, size: Dp, off: Boolean = false) =
    OsBox(look.mark, size, off = off) { WayIcon(way.id, way.icon, kuai.mute, size * 0.5f) }

/** 系统标志；没有 `id` 这个的是灰底加 `other`。 */
@Composable
internal fun OsBox(id: String, size: Dp, modifier: Modifier = Modifier, off: Boolean = false, other: @Composable () -> Unit = {}) {
    val mark = MARKS[id]
    Box(
        modifier
            .size(size)
            .alpha(if (off) 0.55f else 1f)
            .background(mark?.back ?: kuai.rail, RoundedCornerShape(size * 0.3f)),
        contentAlignment = Alignment.Center,
    ) {
        if (mark != null) Ico(mark.icon, mark.tint, size * 0.55f) else other()
    }
}

/** 用什么连的小牌。方块里已经是连接方式的图标时只写字。 */
@Composable
internal fun WayTag(look: HostLook, way: HostWay) {
    val p = kuai
    Row(
        Modifier.background(p.rail, RoundedCornerShape(5.dp)).padding(horizontal = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        if (look.mark.isNotEmpty()) WayIcon(way.id, way.icon, p.mute, 11.dp)
        Text(look.way, color = p.mute, fontSize = 12.sp, lineHeight = 18.sp, maxLines = 1)
    }
}
