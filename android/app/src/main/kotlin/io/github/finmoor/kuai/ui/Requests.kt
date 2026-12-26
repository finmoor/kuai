package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.LifecycleStartEffect
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.ForgeListener
import io.github.finmoor.kuai.core.ForgeStrip
import io.github.finmoor.kuai.core.ForgeTrouble
import io.github.finmoor.kuai.core.RepoForge
import io.github.finmoor.kuai.front.CheckKind
import io.github.finmoor.kuai.front.CheckLine
import io.github.finmoor.kuai.front.RequestKind
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update

// 「改动」页顶上当前分支的合并请求和检查，点进去的那一页（只查看）。写什么、隔多久问由核心算（fr-mobile 的 forge.rs）。

/** 一个仓库的合并请求和检查；变了照着重新要一遍来画。 */
internal class ForgeFeed(val forge: RepoForge) : ForgeListener {
    val turn = MutableStateFlow(0)
    override fun changed() = turn.update { it + 1 }
}

/** 界面看得见时才问平台；离开、切到后台就停，读到的留着。 */
@Composable
internal fun rememberForge(core: Core, host: String, dir: String): ForgeFeed {
    val feed = remember(host, dir) { ForgeFeed(core.repoForge(host, dir)) }
    LifecycleStartEffect(feed) {
        feed.forge.watch(feed)
        onStopOrDispose { feed.forge.leave() }
    }
    return feed
}

@Composable
private fun RequestIcon(kind: RequestKind, size: Dp) {
    val p = kuai
    when (kind) {
        RequestKind.OPEN -> Ico(R.drawable.ic_git_pull_request, p.fg, size)
        RequestKind.DRAFT -> Ico(R.drawable.ic_git_pull_request, p.dim, size)
        RequestKind.MERGED -> Ico(R.drawable.ic_git_merge, p.mute, size)
        RequestKind.CLOSED -> Ico(R.drawable.ic_git_pull_request_closed, p.mute, size)
    }
}

/** 检查的结果；没有检查的不画。 */
@Composable
private fun CheckIcon(kind: CheckKind, size: Dp) {
    val p = kuai
    when (kind) {
        CheckKind.PASS -> Ico(R.drawable.ic_check, p.mute, size)
        CheckKind.FAIL -> Ico(R.drawable.ic_circle_x, p.bad, size)
        CheckKind.RUNNING -> Sticks(size)
        CheckKind.SKIPPED -> Ico(R.drawable.ic_circle_minus, p.mute, size)
        CheckKind.NONE -> {}
    }
}

private fun troubleIcon(name: String): Int = when (name) {
    "hourglass" -> R.drawable.ic_hourglass
    else -> PLUGIN_ICONS[name] ?: R.drawable.ic_triangle_alert
}

/** 「改动」页上面的一行：当前分支的合并请求，没有的写检查，读不到的写原因。 */
@Composable
internal fun RequestStrip(strip: ForgeStrip, onOpen: () -> Unit, onRetry: () -> Unit) {
    val kind = strip.kind
    val opens = strip.request.isNotEmpty() || strip.commit.isNotEmpty()
    val icon: @Composable () -> Unit = {
        when {
            strip.trouble.isNotEmpty() -> Ico(troubleIcon(strip.trouble), kuai.wait, 20.dp)
            kind != null -> RequestIcon(kind, 20.dp)
            else -> CheckIcon(strip.checks, 20.dp)
        }
    }
    RowItem(
        strip.title,
        sub = strip.sub,
        subLines = if (opens) 1 else 3,
        lines = if (opens) 1 else 2,
        size = 16.sp,
        lead = icon,
        onClick = if (opens) onOpen else if (strip.retry) onRetry else null,
    ) {
        when {
            // 右边只有一格：检查的结果，还没有的是箭头
            opens && kind != null && strip.checks != CheckKind.NONE -> CheckIcon(strip.checks, 18.dp)
            opens -> Glyph(R.drawable.ic_chevron_right)
            strip.retry && strip.busy -> Sticks(18.dp)
            strip.retry -> TextLink(stringResource(R.string.retry), onClick = onRetry)
        }
    }
}

/**
 * 一个合并请求：标题、状态，来源、目标、评审，各项检查（点了在浏览器中打开）。没有合并请求的只有检查。
 * `request`、`commit` 见 [ForgeStrip]，`name` 是仓库的名字。
 */
@Composable
internal fun RequestScreen(feed: ForgeFeed, name: String, request: String, commit: String, onBack: () -> Unit) {
    BackHandler(onBack = onBack)
    val p = kuai
    val context = LocalContext.current
    val turn by feed.turn.collectAsState()
    DisposableEffect(feed, request, commit) {
        feed.forge.look(request, commit)
        onDispose { feed.forge.look("", "") }
    }
    val page = remember(feed, turn, request, commit) { feed.forge.page(request, commit, zoneMinutes()) }
    // 平台上已经没有它了
    LaunchedEffect(page == null) { if (page == null) onBack() }
    val line = page?.request
    val url = line?.url.orEmpty()
    Page(
        head = {
            val title = request.ifEmpty { stringResource(R.string.checks) }
            TopBar(title, onBack, sub = listOf(name, page?.site.orEmpty()).filter { it.isNotEmpty() }.joinToString(" · ")) {
                RefreshButton(busy = page?.busy == true) { feed.forge.refresh() }
                if (url.isNotEmpty()) BarButton(R.drawable.ic_external_link, stringResource(R.string.open_in_browser)) { openUrl(context, url) }
            }
        },
    ) { pad ->
        if (page == null) return@Page
        Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(pad).wide()) {
            page.trouble?.let { TroubleLine(it) { feed.forge.refresh() } }
            if (page.loading) Waiting(stringResource(R.string.reading))
            if (line != null) {
                Column(Modifier.padding(start = EDGE, end = EDGE, top = 4.dp, bottom = 6.dp)) {
                    Text(line.title, color = p.fg, fontSize = 22.sp, lineHeight = 31.sp, fontWeight = FontWeight.SemiBold)
                    Text(page.about, color = p.mute, fontSize = 14.5.sp, lineHeight = 21.sp, modifier = Modifier.padding(top = 6.dp))
                    Text(
                        "${line.source} → ${line.target}",
                        color = p.mute,
                        fontSize = 13.sp,
                        lineHeight = 20.sp,
                        fontFamily = FontFamily.Monospace,
                        modifier = Modifier.padding(top = 4.dp),
                    )
                }
            }
            if (page.hasChecks && !page.loading) {
                val count = page.checks.count
                if (line != null || count.isNotEmpty()) SectionLabel(stringResource(R.string.checks), note = checksNote(count))
                page.checks.items.forEach { one -> CheckRow(one) { openUrl(context, one.url) } }
                if (page.checks.items.isEmpty()) Lead(page.noChecks)
            }
            if (line != null && line.review.isNotEmpty()) {
                SectionLabel(stringResource(R.string.request_review))
                Lead(line.review, color = if (line.reviewTone == "warn") p.wait else p.fg)
            }
        }
    }
}

/** 「4/5 通过」；没有的是空的。 */
@Composable
private fun checksNote(count: String): String = if (count.isEmpty()) "" else stringResource(R.string.checks_count, count)

@Composable
private fun CheckRow(one: CheckLine, onClick: () -> Unit) {
    RowItem(one.name, lines = 2, lead = { CheckIcon(one.kind, 18.dp) }, onClick = if (one.url.isEmpty()) null else onClick) { Tail(one.note) }
}

/** 读不到新的：原因，能重试的带「重试」，要去别处设置的写去哪里。 */
@Composable
private fun TroubleLine(trouble: ForgeTrouble, onRetry: () -> Unit) {
    RowItem(
        trouble.title,
        sub = trouble.text,
        subLines = 4,
        lines = 3,
        size = 16.sp,
        lead = { Ico(troubleIcon(trouble.icon), kuai.wait, 20.dp) },
    ) { if (trouble.retry) TextLink(stringResource(R.string.retry), onClick = onRetry) }
}
