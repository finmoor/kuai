package io.github.finmoor.kuai.ui

import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.OutlineRow

/** 大纲：一份文件里的标题，点了跳过去。`at`：现在看到第几个，-1 是还没到第一个。 */
@Composable
internal fun OutlineSheet(rows: List<OutlineRow>, at: Int, onDismiss: () -> Unit, onPick: (OutlineRow) -> Unit) {
    val p = kuai
    val least = rows.minOf { it.level.toInt() }
    val list = rememberLazyListState((at - 3).coerceAtLeast(0))
    Sheet(onDismiss, stringResource(R.string.outline)) {
        LazyColumn(Modifier.fillMaxWidth(), state = list) {
            itemsIndexed(rows) { index, row ->
                val on = index == at
                Text(
                    row.text,
                    color = if (on) p.act else p.fg,
                    fontSize = 16.sp,
                    lineHeight = 24.sp,
                    fontWeight = if (on || row.level.toInt() == least) FontWeight.Medium else FontWeight.Normal,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 10.dp)
                        .then(if (on) Modifier.pickedFace(RoundedCornerShape(12.dp)) else Modifier)
                        .semantics { selected = on }
                        .tap(row.text) {
                            onDismiss()
                            onPick(row)
                        }
                        .padding(start = 14.dp + 16.dp * (row.level.toInt() - least).coerceAtMost(5), end = 14.dp, top = 11.dp, bottom = 11.dp),
                )
            }
        }
    }
}

/** 照各标题的位置（没量到的是 null）看滚到了第几个：最后一个过了 `line` 的。 */
internal fun reached(tops: List<Float?>, line: Float): Int = tops.indexOfLast { it != null && it <= line }
