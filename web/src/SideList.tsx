// 会话页左栏的列表（同电脑版 term_overview/render.rs、rows.rs）：待查看的、固定的、各仓库（目录）一层、临时会话。
// 每行只有名字和右边一格，那一格画什么由核心算好（`SessionRow.side`）。
import { useEffect, useRef } from "preact/hooks";
import { worktree_same_path as same_dir } from "./core/fr_web";
import { groupName } from "./Head";
import { Icon, Logo } from "./icons";
import { t, tf } from "./i18n";
import { openDir } from "./openPath";
import {
  openRepo,
  rename,
  renaming,
  rowMenu,
  sidePrefs,
  togglePinRepo,
  toggleShut,
} from "./sessionMenu";
import { tint } from "./marks";
import { pair } from "./sessionSplit";
import { archives, awayCount, clearAway, go, groups, hostName, link, narrow, reconnect, revealGroup, route, see, type Route, type SessionGroup, type SessionRow, type SideLook } from "./state";
import { focusTerm, keepSide } from "./Term";
import { termPrefs } from "./termPrefs";
import { termMenu } from "./termMenu";
import { commandItems } from "./pluginCommands";
import { menu, type MenuEntry } from "./ui";

/** 会话的程序图标（15 见方）：认得出的画标志，自己加的预设画它的图标，挑了颜色的用挑的；别的是星芒、三角、提示符；
 * 没报程序的画状态圆点。休眠的、结束了的、主机没连着的淡一些。 */
export function AgentIcon(props: { look: SideLook }) {
  const { look } = props;
  if (!look.icon) {
    return (
      <span class={`agi ${look.tone}`}>
        <i class={`agd ${look.dot}`} />
      </span>
    );
  }
  return (
    <span class={`agi ${look.tone}`} style={{ color: tint(look.color) }}>
      <Logo name={look.icon} />
    </span>
  );
}

/** 会话那一行的右边，只有一格（同电脑版 `row_cell`）：要处理的写原因，正在运行是筷子，新回复是蓝点，休眠是月亮，
 * 其余画程序图标。 */
export function RowCell(props: { look: SideLook }) {
  const { look } = props;
  return (
    <span class={`cell ${look.cell === "word" ? look.tint : ""}`}>
      {look.cell === "word" ? (
        look.text
      ) : look.cell === "run" ? (
        <i class="spin" />
      ) : look.cell === "new" ? (
        <i class="dot" role="img" aria-label={t("有新回复")} />
      ) : look.cell === "moon" ? (
        <Icon name="moon" />
      ) : (
        <AgentIcon look={look} />
      )}
    </span>
  );
}

/** 行内改名（双击名字、F2、菜单里的「重命名…」）：回车存，Esc 不改，点到别处也存。 */
function RenameBox(props: { row: SessionRow }) {
  const box = useRef<HTMLInputElement>(null);
  useEffect(() => {
    box.current?.focus();
    box.current?.select();
  }, []);
  const done = (save: boolean) => {
    if (renaming.value !== props.row.id) return;
    if (save) void rename(props.row.id, box.current?.value ?? "");
    else renaming.value = null;
  };
  return (
    <input
      ref={box}
      class="srn"
      value={props.row.title}
      onClick={(event) => event.stopPropagation()}
      onKeyDown={(event) => {
        event.stopPropagation();
        if (event.key === "Enter") done(true);
        if (event.key === "Escape") done(false);
      }}
      onBlur={() => done(true)}
    />
  );
}

/** 左栏里会话的顺序（照画出来的，固定的、收起的仓库里看着的那条都算；同一个只算一次）。 */
export function sideOrder(): string[] {
  const ids = [...document.querySelectorAll<HTMLElement>(".side .sr[data-id]")].map((el) => el.dataset.id ?? "");
  return [...new Set(ids)].filter(Boolean);
}

/** 左栏上的键（同电脑版）：↑↓ 换会话（右边跟着换，焦点留在左栏），Enter、→ 进到终端里。 */
function sideKey(event: KeyboardEvent, id: string): void {
  if (renaming.value === id) return;
  if (event.key === "ArrowDown" || event.key === "ArrowUp") {
    event.preventDefault();
    const ids = sideOrder();
    const next = ids[ids.indexOf(id) + (event.key === "ArrowDown" ? 1 : -1)];
    if (!next) return;
    keepSide.on = true;
    go(`/s/${encodeURIComponent(next)}`);
    requestAnimationFrame(() => document.querySelector<HTMLElement>(`.side .sr[data-id="${CSS.escape(next)}"]`)?.focus());
  } else if (event.key === "Enter" || event.key === "ArrowRight") {
    event.preventDefault();
    if (!focusTerm(id)) document.querySelector<HTMLElement>(".cdock textarea")?.focus();
  }
}

/** 停上去写的：名字、仓库、状态，闲着的写多久以前；在哪个运行环境里。 */
function rowTip(row: SessionRow): string {
  const [first, ...rest] = row.side.tip.split("\n");
  const when = row.side.badge === "ago" || row.side.badge === "unread" ? ` · ${row.side.text}` : "";
  return [first + when, ...rest, row.runner?.tip].filter(Boolean).join("\n");
}

/** 一个会话（同电脑版 `render_term`）：点一下显示它，Ctrl+单击和显示着的并排，双击名字改名；鼠标移上去右边那一格
 * 换成「⋯」。 */
function Row(props: { row: SessionRow; on: boolean }) {
  const { row } = props;
  const look = row.side;
  const open = (event: MouseEvent) => {
    const at = route.value;
    if ((event.ctrlKey || event.metaKey) && !narrow.value) return pair(at.page === "session" ? at.id : null, row.id);
    see(row.id);
    go(`/s/${encodeURIComponent(row.id)}`);
  };
  const editing = renaming.value === row.id;
  // 设置里开了「显示最后一行输出」：名字下面一行等宽小字（同电脑版 `last_line`）
  const tall = termPrefs.value.lastLine && !!look.last;
  return (
    <div
      class={`sr ${props.on ? "on" : ""} ${tall ? "tall" : ""}`}
      data-id={row.id}
      title={editing ? undefined : rowTip(row)}
      role="button"
      tabIndex={-1}
      onClick={open}
      onKeyDown={(event) => sideKey(event, row.id)}
      onContextMenu={(event) => menu(event, rowMenu(row))}
    >
      {editing ? (
        <RenameBox row={row} />
      ) : (
        <span class="tx">
          <span
            class={`nm ${look.tone} ${look.bold ? "b" : ""}`}
            onDblClick={(event) => {
              event.stopPropagation();
              renaming.value = row.id;
            }}
          >
            {row.title}
          </span>
          {tall && <span class="slast">{look.last}</span>}
        </span>
      )}
      <RowCell look={look} />
      <More items={() => rowMenu(row)} />
    </div>
  );
}

/** 行尾的「⋯」：和右键同一个菜单。 */
function More(props: { items: () => MenuEntry[] }) {
  return (
    <button
      class="ib act"
      title={t("更多")}
      onClick={(event) => {
        event.stopPropagation();
        menu(event.currentTarget, props.items());
      }}
    >
      <Icon name="more" />
    </button>
  );
}

/** 一层的头（同电脑版 `folder_head`）：名字；收起时写收起了几个，里面有新回复的加蓝点。点一下收起、展开，双击打开
 * 仓库（不是仓库的目录到文件页）。 */
function GroupHead(props: { group: SessionGroup; shut: boolean; hidden: SessionRow[] }) {
  const { group, shut, hidden } = props;
  const name = groupName(group);
  const box = useRef<HTMLDivElement>(null);
  const flash = revealGroup.value !== null && group.kind !== "scratch" && same_dir(revealGroup.value, group.key);
  useEffect(() => {
    if (!flash) return;
    box.current?.scrollIntoView({ block: "nearest" });
    const done = setTimeout(() => (revealGroup.value = null), 1600);
    return () => clearTimeout(done);
  }, [flash]);
  const fresh = hidden.some((row) => row.side.cell === "new");
  const repo = group.kind === "repo";
  const pinned = sidePrefs.value.repos.includes(group.key);
  const archived = archives.value.find((one) => one.kind === group.kind && same_dir(one.key, group.key))?.rows.length ?? 0;
  const items = (): MenuEntry[] => {
    const list: MenuEntry[] = [];
    if (group.kind !== "scratch") list.push({ text: pinned ? t("取消固定") : t("固定"), run: () => togglePinRepo(group.key) }, { sep: true });
    list.push({ text: t("新建终端"), children: termMenu(group.key, name) });
    list.push({ text: t("新建定时任务…"), run: () => go(`/tasks?new&${new URLSearchParams({ repo: repo ? group.key : "" })}`) });
    if (repo) list.push({ text: t("打开仓库"), run: () => openRepo(group.key) });
    else if (group.kind === "dir") list.push({ text: t("在文件页中打开"), run: () => void openDir(group.key, true) });
    if (archived > 0) list.push({ text: t("查看归档"), trail: String(archived), run: () => go("/archive") });
    if (repo) list.push(...commandItems({ kind: "repo", path: group.key }));
    return list;
  };
  return (
    <div
      class={`sec ${flash ? "flash" : ""}`}
      title={group.kind === "scratch" ? undefined : group.key}
      ref={box}
      onClick={() => toggleShut(group.key)}
      onDblClick={() => (repo ? openRepo(group.key) : group.kind === "dir" && void openDir(group.key, true))}
      onContextMenu={(event) => menu(event, items())}
    >
      <span class="nm">{name}</span>
      {pinned && <Icon name="pin" />}
      {shut && hidden.length > 0 && <em>{hidden.length}</em>}
      {shut && fresh && <i class="dot" title={t("有新回复")} />}
      <Icon name={shut ? "right" : "down"} class={shut ? "" : "rcv"} />
      <span class="sp" />
      <span class="acts">
        <button
          class="ib"
          title={group.kind === "scratch" ? t("新建临时会话") : tf("在 {repo} 中新建会话", { repo: name })}
          onClick={(event) => {
            event.stopPropagation();
            go(group.kind === "scratch" ? "/new" : `/new?dir=${encodeURIComponent(group.key)}`);
          }}
        >
          <Icon name="plus" />
        </button>
        <More items={items} />
      </span>
    </div>
  );
}

/** 一层：头，下面它的会话（收起时只剩正在看的那条）。 */
function Group(props: { group: SessionGroup; at: Route }) {
  const { group, at } = props;
  const current = at.page === "session" ? at.id : "";
  const shut = sidePrefs.value.shut.includes(group.key);
  const shown = shut ? group.sessions.filter((row) => row.id === current) : group.sessions;
  const hidden = shut ? group.sessions.filter((row) => row.id !== current) : [];
  return (
    <>
      <GroupHead group={group} shut={shut} hidden={hidden} />
      {shown.map((row) => (
        <Row key={row.id} row={row} on={row.id === current} />
      ))}
    </>
  );
}

/** 主机没连着（同电脑版 `render_connect`）：「主机未连接」和「连接 X」。 */
function Offline() {
  const connecting = link.value.phase === "connecting";
  return (
    <div class="soff">
      {t("主机未连接")}
      <button class="btn" disabled={connecting} onClick={() => reconnect(true)}>
        {connecting ? <span class="spin" /> : <Icon name="plug" />}
        {tf("连接 {name}", { name: hostName() })}
      </button>
    </div>
  );
}

/** 重开页面、重连以后离开期间有新输出的：顶上一条，可以全部标为已看（同电脑版 render.rs 的 `away`）。 */
export function AwayBar() {
  const n = awayCount.value;
  if (n === 0) return null;
  return (
    <div class="saway">
      <Icon name="bell" />
      <span class="tx">{tf("离开期间 {n} 个终端有新输出", { n })}</span>
      <button onClick={clearAway}>{t("全部标为已看")}</button>
    </div>
  );
}

/** 左栏的会话列表：待查看的、固定的会话，各仓库、目录（固定的在前），临时会话。一个会话只列一次。 */
export function SessionList(props: { at: Route }) {
  const { at } = props;
  if (link.value.phase !== "live" && groups.value.length === 0) return <Offline />;
  const all = groups.value;
  const prefs = sidePrefs.value;
  const current = at.page === "session" ? at.id : "";
  const rows = all.flatMap((group) => group.sessions);
  const needs = (row: SessionRow) => row.state === "waiting" || row.state === "failed";
  const waiting = rows.filter(needs);
  const pinned = prefs.terms.flatMap((id) => rows.filter((row) => row.id === id && !needs(row)));
  const listed = new Set([...waiting, ...pinned].map((row) => row.id));
  const rest = all.flatMap((group) => {
    const sessions = group.sessions.filter((row) => !listed.has(row.id));
    return sessions.length > 0 ? [{ ...group, sessions }] : [];
  });
  const first = (group: SessionGroup) => (group.kind !== "scratch" && prefs.repos.includes(group.key) ? 0 : 1);
  const some = (title: string, list: SessionRow[]) =>
    list.length > 0 && (
      <>
        <div class="sec">
          <span class="nm">{title}</span>
        </div>
        {list.map((row) => (
          <Row key={row.id} row={row} on={row.id === current} />
        ))}
      </>
    );
  if (rows.length === 0) return <div class="sempty">{t("暂无会话")}</div>;
  return (
    <>
      {some(t("待查看"), waiting)}
      {some(t("已固定"), pinned)}
      {rest
        .sort((a, b) => first(a) - first(b))
        .map((group) => (
          <Group key={`${group.kind}:${group.key}`} group={group} at={at} />
        ))}
    </>
  );
}
