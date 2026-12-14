package io.github.finmoor.kuai.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.core.MdBlock
import io.github.finmoor.kuai.core.MdKind
import io.github.finmoor.kuai.core.MdSpan

/** 核心拆好的 Markdown（fr-mobile 的 md.rs）：段落、标题、列表、引用、代码块、分隔线。整段可选中文字。 */
@Composable
fun Markdown(blocks: List<MdBlock>, color: Color = kuai.fg, size: TextUnit = 15.sp, modifier: Modifier = Modifier) {
    SelectionContainer(modifier) {
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            for (block in blocks) MdBlockView(block, color, size)
        }
    }
}

/** 对话列表里回答的一块，单独一项（见 Chat.kt 的 `Entry`）：这一块里可选中文字。 */
@Composable
fun SelectableBlock(block: MdBlock, modifier: Modifier = Modifier, size: TextUnit = 15.sp) {
    SelectionContainer(modifier) { MdBlockView(block, size = size) }
}

/** 一块：段落、标题、列表项、引用、代码块、分隔线。 */
@Composable
fun MdBlockView(block: MdBlock, color: Color = kuai.fg, size: TextUnit = 15.sp) {
    val p = kuai
    when (block.kind) {
        MdKind.PARAGRAPH -> Text(spans(block.spans), color = color, fontSize = size, lineHeight = size * 1.6f)
        MdKind.HEADING -> {
            val scale = when (block.level.toInt()) {
                1 -> 1.3f
                2 -> 1.18f
                else -> 1.06f
            }
            Text(
                spans(block.spans),
                color = color,
                fontSize = size * scale,
                fontWeight = FontWeight.SemiBold,
                lineHeight = size * scale * 1.4f,
                modifier = Modifier.padding(top = 4.dp),
            )
        }
        MdKind.ITEM -> Row(Modifier.padding(start = (block.level.toInt() * 18).dp)) {
            Text(
                block.marker,
                color = p.mute,
                fontSize = size,
                lineHeight = size * 1.6f,
                modifier = Modifier.widthIn(min = 18.dp).padding(end = 6.dp),
            )
            Text(spans(block.spans), color = color, fontSize = size, lineHeight = size * 1.6f)
        }
        // 左边的竖线画在文字底下，不用固有高度量两遍
        MdKind.QUOTE -> {
            val line = p.line
            Text(
                spans(block.spans),
                color = p.mute,
                fontSize = size,
                lineHeight = size * 1.6f,
                modifier = Modifier
                    .drawBehind {
                        drawRoundRect(line, size = Size(3.dp.toPx(), this.size.height), cornerRadius = CornerRadius(2.dp.toPx()))
                    }
                    .padding(start = 13.dp),
            )
        }
        MdKind.CODE -> CodeBox(block.code)
        MdKind.RULE -> Box(Modifier.fillMaxWidth().padding(vertical = 4.dp).height(1.dp).background(p.line))
    }
}

/** 等宽字的框，长行横着滑。 */
@Composable
fun CodeBox(code: String, modifier: Modifier = Modifier) {
    val p = kuai
    Box(
        modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(10.dp))
            .background(p.surf)
            .horizontalScroll(rememberScrollState())
            .padding(horizontal = 12.dp, vertical = 10.dp),
    ) {
        Text(code.trimEnd(), color = p.fg, fontSize = 12.5.sp, lineHeight = 19.sp, fontFamily = FontFamily.Monospace, softWrap = false)
    }
}

@Composable
private fun spans(list: List<MdSpan>): AnnotatedString {
    val p = kuai
    return remember(list, p) { annotated(list, p) }
}

private fun annotated(list: List<MdSpan>, p: Palette): AnnotatedString = buildAnnotatedString {
    for (span in list) {
        val style = SpanStyle(
            fontWeight = if (span.bold) FontWeight.SemiBold else null,
            fontStyle = if (span.italic) FontStyle.Italic else null,
            fontFamily = if (span.code) FontFamily.Monospace else null,
            background = if (span.code) p.surf else Color.Unspecified,
            textDecoration = if (span.strike) TextDecoration.LineThrough else null,
        )
        if (span.link.isNotEmpty()) {
            withLink(LinkAnnotation.Url(span.link, TextLinkStyles(SpanStyle(color = p.accText)))) {
                withStyle(style) { append(span.text) }
            }
        } else {
            withStyle(style) { append(span.text) }
        }
    }
}
