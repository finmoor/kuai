package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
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
        RequestKind.OPEN -> Ico(R.drawable.ic_git_pull_request, p.green, size)
        RequestKind.DRAFT -> Ico(R.drawable.ic_git_pull_request, p.mute, size)
        RequestKind.MERGED -> Ico(R.drawable.ic_git_merge, p.hues[1], size)
        RequestKind.CLOSED -> Ico(R.drawable.ic_git_pull_request_closed, p.red, size)
    }
}

/** 检查的结果；没有检查的不画。 */
@Composable
private fun CheckIcon(kind: CheckKind, size: Dp) {
    val p = kuai
    when (kind) {
        CheckKind.PASS -> Ico(R.drawable.ic_circle_check, p.green, size)
        CheckKind.FAIL -> Ico(R.drawable.ic_circle_x, p.red, size)
        CheckKind.RUNNING -> Box(Modifier.size(size), contentAlignment = Alignment.Center) { Spinner(size - 3.dp) }
        CheckKind.SKIPPED -> Ico(R.drawable.ic_circle_minus, p.mute, size)
        CheckKind.NONE -> {}
    }
}

private fun troubleIcon(name: String): Int = when (name) {
    "hourglass" -> R.drawable.ic_hourglass
    else -> PLUGIN_ICONS[name] ?: R.drawable.ic_triangle_alert
}

/** 「改动」页顶上的一条：当前分支的合并请求，没有的写检查，读不到的写原因。 */
@Composable
internal fun RequestStrip(strip: ForgeStrip, onOpen: () -> Unit, onRetry: () -> Unit) {
    val p = kuai
    val kind = strip.kind
    val opens = strip.request.isNotEmpty() || strip.commit.isNotEmpty()
    val click = if (opens) onOpen else onRetry
    Row(
        Modifier
            .padding(start = 16.dp, end = 16.dp, top = 8.dp, bottom = 10.dp)
            .fillMaxWidth()
            .clip(RoundedCornerShape(16.dp))
            .background(p.surf)
            .then(if (opens || strip.retry) Modifier.clickable(onClick = click) else Modifier)
            .heightIn(min = 60.dp)
            .padding(start = 16.dp, end = 12.dp, top = 10.dp, bottom = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        when {
            strip.trouble.isNotEmpty() -> Ico(troubleIcon(strip.trouble), p.waitText, size = 20.dp)
            kind != null -> RequestIcon(kind, 20.dp)
            else -> CheckIcon(strip.checks, 20.dp)
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(
                strip.title,
                color = p.fg,
                fontSize = 15.sp,
                fontWeight = FontWeight.SemiBold,
                maxLines = if (opens) 1 else 2,
                overflow = TextOverflow.Ellipsis,
            )
            if (strip.sub.isNotEmpty()) {
                Text(strip.sub, color = p.mute, fontSize = 13.sp, maxLines = if (opens) 1 else 3, overflow = TextOverflow.Ellipsis)
            }
        }
        if (kind != null) CheckIcon(strip.checks, 18.dp)
        when {
            opens -> Ico(R.drawable.ic_chevron_right, p.mute, size = 16.dp)
            strip.retry && strip.busy -> Spinner(16.dp)
            strip.retry -> Text(stringResource(R.string.retry), color = p.accText, fontSize = 13.5.sp, fontWeight = FontWeight.SemiBold)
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
    Column(Modifier.fillMaxSize().background(p.bg).statusBarsPadding()) {
        val title = request.ifEmpty { stringResource(R.string.checks) }
        TitleBar(title, listOf(name, page?.site.orEmpty()).filter { it.isNotEmpty() }.joinToString(" · "), onBack) {
            RefreshButton(busy = page?.busy == true) { feed.forge.refresh() }
        }
        if (page == null) return@Column
        page.trouble?.let { TroubleStrip(it) { feed.forge.refresh() } }
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState()).wide()) {
            if (page.loading) Waiting(stringResource(R.string.reading))
            if (line != null) {
                Text(
                    line.title,
                    color = p.fg,
                    fontSize = 19.sp,
                    lineHeight = 26.sp,
                    fontWeight = FontWeight.SemiBold,
                    modifier = Modifier.padding(start = 20.dp, end = 20.dp, top = 6.dp),
                )
                Row(
                    Modifier.padding(start = 20.dp, end = 20.dp, top = 8.dp, bottom = 14.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    RequestIcon(line.kind, 17.dp)
                    Text(page.about, color = p.mute, fontSize = 14.sp)
                }
                Group {
                    Field(stringResource(R.string.request_source), line.source)
                    Field(stringResource(R.string.request_target), line.target)
                    if (line.review.isNotEmpty()) {
                        val tone = when (line.reviewTone) {
                            "ok" -> p.green
                            "warn" -> p.waitText
                            else -> null
                        }
                        Field(stringResource(R.string.request_review), line.review, color = tone)
                    }
                }
            }
            if (page.hasChecks && !page.loading) {
                val count = page.checks.count
                if (line != null || count.isNotEmpty()) {
                    SectionLabel(if (count.isEmpty()) stringResource(R.string.checks) else stringResource(R.string.checks_count, count))
                }
                if (page.checks.items.isNotEmpty()) {
                    Group {
                        page.checks.items.forEachIndexed { i, one ->
                            if (i > 0) Box(Modifier.fillMaxWidth().padding(start = 46.dp).height(1.dp).background(p.line))
                            CheckRow(one) { openUrl(context, one.url) }
                        }
                    }
                } else {
                    Text(page.noChecks, color = p.mute, fontSize = 14.sp, modifier = Modifier.padding(horizontal = 20.dp, vertical = 8.dp))
                }
            }
            Spacer(Modifier.height(16.dp))
            if (url.isEmpty()) Spacer(Modifier.navigationBarsPadding())
        }
        if (url.isNotEmpty()) {
            Box(Modifier.navigationBarsPadding().wide().padding(start = 16.dp, end = 16.dp, top = 10.dp, bottom = 14.dp)) {
                SecondaryButton(stringResource(R.string.open_in_browser), icon = R.drawable.ic_external_link) { openUrl(context, url) }
            }
        }
    }
}

@Composable
private fun CheckRow(one: CheckLine, onClick: () -> Unit) {
    val p = kuai
    Row(
        Modifier
            .fillMaxWidth()
            .then(if (one.url.isEmpty()) Modifier else Modifier.clickable(onClick = onClick))
            .heightIn(min = 48.dp)
            .padding(horizontal = 16.dp, vertical = 11.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        CheckIcon(one.kind, 18.dp)
        Text(one.name, color = p.fg, fontSize = 15.sp, maxLines = 2, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
        Text(one.note, color = p.mute, fontSize = 13.sp)
    }
}

/** 读不到新的：原因，能重试的带「重试」，要去别处设置的写去哪里。 */
@Composable
private fun TroubleStrip(trouble: ForgeTrouble, onRetry: () -> Unit) {
    val p = kuai
    Row(
        Modifier.fillMaxWidth().background(p.waitBg).padding(horizontal = 16.dp, vertical = 9.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Ico(troubleIcon(trouble.icon), p.waitText, size = 17.dp)
        Column(Modifier.weight(1f)) {
            Text(trouble.title, color = p.fg, fontSize = 13.5.sp, fontWeight = FontWeight.Medium)
            if (trouble.text.isNotEmpty()) Text(trouble.text, color = p.mute, fontSize = 13.sp)
        }
        if (trouble.retry) {
            Text(
                stringResource(R.string.retry),
                color = p.accText,
                fontSize = 13.5.sp,
                fontWeight = FontWeight.SemiBold,
                modifier = Modifier.clip(RoundedCornerShape(8.dp)).clickable(onClick = onRetry).padding(horizontal = 8.dp, vertical = 6.dp),
            )
        }
    }
}
