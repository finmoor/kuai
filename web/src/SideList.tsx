// 会话页左栏的列表（同电脑版 term_overview/render.rs、rows.rs）：「已固定」、各仓库（目录）一层、临时会话。
// 行的样子由核心算好（`SessionRow.side`，同电脑版 `agent_icon`、`row_status`）。
import { useEffect, useRef } from "preact/hooks";
import { worktree_same_path as same_dir } from "./core/fr_web";
import { Avatar, groupName } from "./Head";
import { Icon, Logo } from "./icons";
import { t, tf } from "./i18n";
import { openDir } from "./openPath";
import { RunnerIcon } from "./Runner";
import {
  archive,
  closesByArchive,
  end,
  openRepo,
  rename,
  renaming,
  rowMenu,
  sidePrefs,
  togglePinRepo,
  togglePinTerm,
  toggleShut,
} from "./sessionMenu";
import { archives, awayCount, clearAway, go, groups, hostName, link, reconnect, revealGroup, see, type Route, type SessionGroup, type SessionRow, type SideLook } from "./state";
import { focusTerm, keepSide } from "./Term";
import { termPrefs } from "./termPrefs";
import { termMenu } from "./termMenu";
import { commandItems } from "./pluginCommands";
import { menu, type MenuEntry } from "./ui";

/** 会话前面的程序图标（同电脑版 `agent_icon`，15 见方）：认得出的画标志、用它的颜色；别的是星芒、三角、
 * 提示符；没报程序的画状态圆点。休眠的淡一半，结束了的、主机没连着的淡一档。 */
export function AgentIcon(props: { look: SideLook }) {
  const { look } = props;
  if (!look.icon) {
    return (
      <span class={`agi ${look.tone}`}>
        <i class={`agd ${look.dot}`} />
      </span>
    );
  }
  const color = look.color;
  const tone = color.startsWith("hue") ? `p${color}` : color === "fg" ? "pfg" : color ? "" : "pmut";
  return (
    <span class={`agi ${look.tone} ${tone}`} style={color.startsWith("#") ? { color } : undefined}>
      <Logo name={look.icon} />
    </span>
  );
}

/** 行尾的状态（同电脑版 `row_status`）。 */
export function RowBadge(props: { look: SideLook }) {
  const { look } = props;
  const icon: Partial<Record<SideLook["badge"], string>> = {
    proxy: "loaderCircle",
    trouble: "triangleAlert",
    ask: "shieldAlert",
    question: "messageSquare",
    running: "loaderCircle",
    waking: "loaderCircle",
  };
  return (
    <span class={`rbd ${look.badge}`}>
      {look.badge === "unread" ? <i /> : icon[look.badge] && <Icon name={icon[look.badge] as string} />}
      {look.text}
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

/** 一个会话（同电脑版 `render_term`、`render_pinned_term`）：`pinned` 是「已固定」里的那一行（顶格，名字后面
 * 是它的仓库）。鼠标移上去行尾换成固定（取消固定）和归档（结束）。 */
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
    if (!focusTerm(id)) document.querySelector<HTMLElement>(".chat textarea")?.focus();
  }
}

function Row(props: { row: SessionRow; on: boolean; pinned?: boolean; place?: string }) {
  const { row } = props;
  const look = row.side;
  const pinnedHere = sidePrefs.value.terms.includes(row.id);
  const open = () => {
    see(row.id);
    go(`/s/${encodeURIComponent(row.id)}`);
  };
  const editing = renaming.value === row.id;
  // 设置里开了「显示最后一行输出」：名字下面一行等宽小字（同电脑版 `last_line`）
  const tall = termPrefs.value.lastLine;
  const line = (
    <>
      <AgentIcon look={look} />
      {editing ? (
        <RenameBox row={row} />
      ) : (
        <span
          class={`nm ${look.tone} ${look.bold ? "b" : ""}`}
          onDblClick={(event) => {
            event.stopPropagation();
            renaming.value = row.id;
          }}
        >
          {row.title}
        </span>
      )}
      {!editing && (
        <span class="stail">
          {props.pinned && <span class="splace">{props.place}</span>}
          {!props.pinned && pinnedHere && <Icon name="pin" class="spin" />}
          {row.runner && <RunnerIcon runner={row.runner} />}
          <RowBadge look={look} />
        </span>
      )}
    </>
  );
  return (
    <div
      class={`sr ${props.on ? "on" : ""} ${props.pinned ? "top" : ""} ${tall ? "tall" : ""}`}
      data-id={row.id}
      title={look.tip}
      role="button"
      tabIndex={-1}
      onClick={open}
      onKeyDown={(event) => sideKey(event, row.id)}
      onContextMenu={(event) => menu(event, rowMenu(row))}
    >
      {tall ? (
        <>
          <div class="sline">{line}</div>
          <div class="slast">{look.last}</div>
        </>
      ) : (
        line
      )}
      {!editing && (
        <span class="sact">
          <button
            class="ib"
            title={pinnedHere ? t("取消固定") : t("固定")}
            onClick={(event) => {
              event.stopPropagation();
              togglePinTerm(row.id);
            }}
          >
            <Icon name={pinnedHere ? "pinOff" : "pin"} />
          </button>
          {!props.pinned && (
            <button
              class="ib"
              title={closesByArchive(row) ? t("归档") : t("结束终端")}
              onClick={(event) => {
                event.stopPropagation();
                void (closesByArchive(row) ? archive(row) : end(row));
              }}
            >
              <Icon name="x" />
            </button>
          )}
        </span>
      )}
    </div>
  );
}

/** 一层的头（同电脑版 `folder_head`）：色块、名字；收起时写收起了几个，里面有要看的加一个点；悬停时个数换成
 * 「+」；右边箭头。点一下收起、展开，双击打开仓库（不是仓库的目录到文件页）。 */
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
  const dot = hidden.some((row) => ["trouble", "ask", "question"].includes(row.side.badge))
    ? ["wait", t("有会话待查看")]
    : hidden.some((row) => row.side.badge === "unread")
      ? ["new", t("有新回复")]
      : hidden.some((row) => row.side.badge === "running")
        ? ["run", t("有会话正在运行")]
        : null;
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
      class={`rr ${flash ? "flash" : ""}`}
      title={group.kind === "scratch" ? undefined : group.key}
      ref={box}
      onClick={() => toggleShut(group.key)}
      onDblClick={() => (repo ? openRepo(group.key) : group.kind === "dir" && void openDir(group.key, true))}
      onContextMenu={(event) => menu(event, items())}
    >
      <Avatar name={name} kind={group.kind} />
      <span class="nm">{name}</span>
      {shut && dot && <i class={`rdot ${dot[0]}`} title={dot[1]} />}
      <span class="rslot">
        {shut && hidden.length > 0 && <span class="rcount">{hidden.length}</span>}
        <button
          class="ib add"
          title={group.kind === "scratch" ? t("新建临时会话") : tf("在 {repo} 中新建会话", { repo: name })}
          onClick={(event) => {
            event.stopPropagation();
            go(group.kind === "scratch" ? "/new" : `/new?dir=${encodeURIComponent(group.key)}`);
          }}
        >
          <Icon name="plus" />
        </button>
      </span>
      <Icon name={shut ? "right" : "down"} class="rcv" />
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

/** 「已固定」那一节的头。 */
function PinHead() {
  return (
    <div class="sgh">
      <Icon name="pin" />
      {t("已固定")}
    </div>
  );
}

/** 主机没连着（同电脑版 `render_connect`）：「主机未连接」和「连接 X」。 */
function Offline() {
  const connecting = link.value.phase === "connecting";
  return (
    <div class="soff">
      {t("主机未连接")}
      <button class="btn bsm" disabled={connecting} onClick={() => reconnect(true)}>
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

/** 左栏的会话列表：「已固定」（会话、仓库），分隔线，各仓库、目录，临时会话。 */
export function SessionList(props: { at: Route }) {
  const { at } = props;
  if (link.value.phase !== "live" && groups.value.length === 0) return <Offline />;
  const all = groups.value;
  const prefs = sidePrefs.value;
  const current = at.page === "session" ? at.id : "";
  const pinnedRows = prefs.terms
    .map((id) => {
      const group = all.find((one) => one.sessions.some((row) => row.id === id));
      const row = group?.sessions.find((one) => one.id === id);
      return row && group ? { row, place: groupName(group) } : null;
    })
    .filter((one): one is { row: SessionRow; place: string } => one !== null);
  const pinnedGroups = all.filter((group) => group.kind !== "scratch" && prefs.repos.includes(group.key));
  const rest = all.filter((group) => !pinnedGroups.includes(group));
  const hasPinned = pinnedRows.length > 0 || pinnedGroups.length > 0;
  if (!hasPinned && rest.length === 0) return <div class="sempty">{t("暂无会话")}</div>;
  return (
    <>
      {hasPinned && <PinHead />}
      {pinnedRows.map(({ row, place }) => (
        <Row key={`pin:${row.id}`} row={row} on={row.id === current} pinned place={place} />
      ))}
      {pinnedGroups.map((group) => (
        <Group key={`${group.kind}:${group.key}`} group={group} at={at} />
      ))}
      {hasPinned && rest.length > 0 && <div class="ssep" />}
      {rest.map((group) => (
        <Group key={`${group.kind}:${group.key}`} group={group} at={at} />
      ))}
    </>
  );
}
