package io.github.finmoor.kuai.ui

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.skillAdopting
import io.github.finmoor.kuai.core.skillMending
import io.github.finmoor.kuai.front.SkillGroup
import io.github.finmoor.kuai.front.SkillOwn
import io.github.finmoor.kuai.front.SkillRelease
import io.github.finmoor.kuai.front.Tool
import kotlinx.coroutines.launch

// 技能页上的几个弹层：各程序自有的一行、由 Kuai 接管它，一个来源的整组（开关、停止管理），链接被人动过的怎么办。清单在
// Skills.kt。

/** 各程序自有的一行：一个，或者链接到同一个文件夹的几个。失效的只能移除。 */
@Composable
internal fun OwnLine(one: SkillOwn, live: Boolean, onDrop: () -> Unit, onOpen: () -> Unit) {
    val count = if (one.count > 0u) pluralStringResource(R.plurals.skill_count, one.count.toInt(), one.count.toInt()) else ""
    RowItem(
        one.name,
        sub = listOf(count, one.at).filled(),
        subLines = 2,
        subColor = if (one.dead) kuai.bad else null,
        lead = { if (one.count > 0u) Ico(R.drawable.ic_folder, kuai.ico, 20.dp) else MarkTile(one.mark) },
        onClick = if (one.dead) null else onOpen,
    ) { if (one.dead) TextLink(one.drop, enabled = live, onClick = onDrop) }
}

/** 点开一行：是什么、哪几家可用，能做的几样。 */
@Composable
internal fun SkillOwnSheet(desk: SkillDesk, one: SkillOwn, live: Boolean, onAdopt: () -> Unit, onPeek: (SkillPeek) -> Unit, onDismiss: () -> Unit) {
    // 几个的先列出来，点了看那一个
    var listing by remember { mutableStateOf(false) }
    val list = remember(one) { if (one.count > 0u) skillAdopting(desk.shelf.orEmpty(), one.paths)?.picks.orEmpty() else emptyList() }
    fun leave(then: () -> Unit) {
        onDismiss()
        then()
    }
    Sheet(onDismiss, one.name, scroll = true) {
        if (listing) {
            list.forEach { it -> RowItem(it.name, sub = it.about, subLines = 2, onClick = { leave { onPeek(SkillPeek(it.name, path = it.path)) } }) }
            return@Sheet
        }
        if (one.about.isNotEmpty()) SheetText(one.about)
        SheetText(one.by)
        Mono(one.at)
        if (one.adopt.isNotEmpty() && live) MenuRow(R.drawable.ic_layers, one.adopt) { leave(onAdopt) }
        MenuRow(R.drawable.ic_file_text, stringResource(R.string.skill_open)) {
            if (list.isEmpty()) leave { onPeek(SkillPeek(one.name, path = one.paths.first())) } else listing = true
        }
        if (one.drop.isNotEmpty() && live) MenuRow(R.drawable.ic_trash, one.drop, danger = true) { leave { desk.drop(one) } }
    }
}

/** 由 Kuai 接管：选哪几个，留在原处还是移过来，以后新增的加不加。 */
@Composable
internal fun SkillAdoptSheet(desk: SkillDesk, own: SkillOwn, live: Boolean, onDismiss: () -> Unit) {
    val scope = rememberCoroutineScope()
    val view = remember(own) { skillAdopting(desk.shelf.orEmpty(), own.paths) }
    LaunchedEffect(view) { if (view == null) onDismiss() }
    if (view == null) return
    var picked by remember { mutableStateOf(view.picks.map { it.path }) }
    var stay by remember { mutableStateOf(view.ways.firstOrNull()?.stay ?: true) }
    var auto by remember { mutableStateOf(true) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val many = view.picks.isNotEmpty()
    val full = picked.size == view.picks.size
    Sheet({ if (!busy) onDismiss() }, view.title, scroll = true) {
        Mono(view.at)
        view.picks.forEach { one ->
            val on = one.path in picked
            RowItem(one.name, sub = one.about, lead = { CheckMark(on) }, onClick = if (busy) null else ({ picked = if (on) picked - one.path else picked + one.path }))
        }
        if (many) MenuSep()
        SkillWays(view.ways, stay, enabled = !busy) { stay = it }
        if (view.auto.isNotEmpty() && stay) SwitchRow(view.auto, auto && full, enabled = !busy && full) { auto = it }
        ErrorLine(error)
        Btns {
            Btn(stringResource(R.string.cancel), Modifier.weight(1f), enabled = !busy, onClick = onDismiss)
            Btn(view.action, Modifier.weight(1f), Kind.MAIN, enabled = live && (!many || picked.isNotEmpty()), busy = busy) {
                busy = true
                error = null
                scope.launch {
                    val join = view.auto.isNotEmpty() && stay && full && auto
                    call { desk.core.skillsAdopt(desk.host, if (many) picked else own.paths, stay, join) }.fold({
                        desk.put(it)
                        onDismiss()
                    }, { error = it.reason() })
                    busy = false
                }
            }
        }
    }
}

/** 一个来源的整组：在哪、自动加入、整组的开关，停止管理或删除。 */
@Composable
internal fun SkillGroupSheet(desk: SkillDesk, group: SkillGroup, live: Boolean, onDismiss: () -> Unit) {
    // 点了停止管理：确认里写别的主机跟不跟着删，要问一次
    var release by remember { mutableStateOf<SkillRelease?>(null) }
    var asking by remember { mutableStateOf(false) }
    LaunchedEffect(group.id, desk.shelf) { release = call { desk.core.skillsReleasing(desk.host, desk.shelf.orEmpty(), group.id) }.getOrNull() }
    val view = release
    if (asking && view != null) return ReleaseSheet(desk, view, live, onDismiss)
    Sheet(onDismiss, group.title, scroll = true) {
        if (group.at.isNotEmpty()) Mono(group.at)
        if (group.note.isNotEmpty()) SheetText(group.note)
        if (group.joins) SwitchRow(stringResource(R.string.source_auto), group.auto, enabled = live) { desk.join(group.id, it) }
        SectionLabel(stringResource(R.string.skill_programs))
        group.seats.forEach { seat ->
            SwitchRow(seat.name, seat.on, sub = seat.note.ifEmpty { null }, lead = { ToolIco(Tool.Program(seat.id), 20.dp, faint = !seat.on) }, enabled = live && !seat.look.stuck) {
                desk.flipAll(group, seat)
            }
        }
        if (view != null && live) {
            MenuSep()
            MenuRow(R.drawable.ic_trash, "${view.action}…", danger = true) { asking = true }
        }
    }
}

@Composable
private fun ReleaseSheet(desk: SkillDesk, view: SkillRelease, live: Boolean, onDismiss: () -> Unit) {
    var keep by remember { mutableStateOf(false) }
    Sheet(onDismiss, view.title, scroll = true) {
        if (view.body.isNotEmpty()) SheetText(view.body)
        if (view.keep.isNotEmpty()) SwitchRow(view.keep, keep) { keep = it }
        Btns {
            Btn(stringResource(R.string.cancel), Modifier.weight(1f), onClick = onDismiss)
            Btn(view.action, Modifier.weight(1f), Kind.BAD, enabled = live) {
                onDismiss()
                desk.change { desk.core.skillsRelease(desk.host, view.names, keep) }
            }
        }
    }
}

/** 放好的链接被人动过：恢复，还是保持现状。 */
@Composable
internal fun SkillMendSheet(desk: SkillDesk, name: String, program: String, live: Boolean, onDismiss: () -> Unit) {
    val view = remember(name, program) { skillMending(desk.shelf.orEmpty(), name, program) }
    LaunchedEffect(view) { if (view == null) onDismiss() }
    if (view == null) return
    fun mend(back: Boolean) {
        onDismiss()
        desk.change { desk.core.skillsMend(desk.host, name, program, back) }
    }
    Sheet(onDismiss, view.title, scroll = true) {
        SheetText(view.body)
        Btns {
            Btn(view.leave, Modifier.weight(1f), enabled = live) { mend(false) }
            Btn(view.back, Modifier.weight(1f), Kind.MAIN, enabled = live) { mend(true) }
        }
    }
}
