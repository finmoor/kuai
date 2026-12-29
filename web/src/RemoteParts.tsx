// 远程页各处共用的小件：主机的图标、状态、右边的面板、打开着的顶栏、缺插件时盖着的一块、连接路径、连接图、表单里的
// 下拉。
import { Fragment, type ComponentChildren } from "preact";
import { useEffect } from "preact/hooks";
import { Back } from "./Head";
import { Icon } from "./icons";
import { t, tf, tk } from "./i18n";
import { PluginMark } from "./pluginMark";
import { loadPlugins } from "./plugins";
import * as S from "./sshState";
import { generation, go, link, narrow } from "./state";
import { menu, type MenuEntry } from "./ui";

/** 打开着的主机的状态点 */
export const DOT: Record<S.TermState, string> = {
  connecting: "off",
  connected: "",
  failed: "bad",
  lost: "off",
  unknown: "off",
};

/** 状态点的提示（同电脑版 `mark_tip`）。 */
export const MARK_TIP: Record<S.TermState, string> = {
  connecting: tk("正在连接"),
  connected: tk("已连接"),
  failed: tk("连接失败"),
  lost: tk("连接已断开"),
  unknown: tk("状态未知"),
};

/** 左栏一行、打开着的一种视图的图标。 */
export const VIEW_ICON: Record<S.ViewId, string> = { terminal: "term", files: "files", web: "globe" };

/** 主机的图标，灰的（同电脑版 `way_mark`）：SSH 是主机图标，插件连的画连接方式的，缺插件的画断开的插头。 */
export function WayMark(props: { way?: S.HostWay }) {
  const { way } = props;
  if (way?.missing) return <Icon name="unplug" />;
  return way?.id ? <PluginMark svg={way.icon} /> : <Icon name="server" />;
}

/** 主机页右边的面板（同电脑版 `panel`）：一块圆角的面。顶上标题、右边一句状态和关闭，下面整块一起滚。 */
export function SidePanel(props: { mark?: ComponentChildren; title: string; note?: string; closing?: string; onClose: () => void; children: ComponentChildren }) {
  return (
    <div class="sdet">
      <div class="sdh">
        {props.mark}
        <b>{props.title}</b>
        {props.note && <span>{props.note}</span>}
        <button class="ib" title={props.closing ?? t("关闭")} onClick={props.onClose}>
          <Icon name="x" />
        </button>
      </div>
      <div class="dbody">{props.children}</div>
    </div>
  );
}

/** 左栏一行、并排的一格后面的状态（同电脑版 `mark_badge`）：正在连是筷子，连不上是红的，断开写一句；连着的不标。
 * `brief`：左栏缩着一半，不写字。 */
export function StateMark(props: { state: S.TermState; brief?: boolean }) {
  const { state, brief } = props;
  if (state === "connecting") return <i class="spin sm" />;
  if (state === "failed") return brief ? <i class="sd bad" /> : <span class="smk bad">{t("连接失败")}</span>;
  return state === "connected" || brief ? null : <span class="smk">{t("已断开")}</span>;
}

/** 列着的主机缺这几个插件：读一次插件列表，没装的和停用了的按钮不一样。 */
export function useLacks(names: string[]): void {
  const key = [...new Set(names.filter(Boolean))].sort().join(" ");
  const round = generation.value;
  useEffect(() => {
    if (key && link.value.phase === "live") void loadPlugins();
  }, [key, round]);
}

/** 缺插件、网页里打不开的：盖住右边，写明缺什么、怎么办。`title` 不给的写「无法连接」。 */
export function LackCover(props: { name: string; way: S.HostWay; title?: string }) {
  const { missing, refuse } = props.way;
  useLacks([missing]);
  const lack = missing ? S.lackOf(props.way) : null;
  if (lack?.text === "") {
    return (
      <div class="scover">
        <i class="spin" />
      </div>
    );
  }
  return (
    <div class="scover">
      <div class="in">
        <h3>
          <i class="sd off" />
          {props.title ?? tf("无法连接 {host}", { host: props.name })}
        </h3>
        <p class="why plain">{lack ? lack.text : refuse}</p>
        {lack?.action && (
          <button class="btn pri" onClick={() => void S.mend(props.way)}>
            {lack.button}
          </button>
        )}
      </div>
    </div>
  );
}

/**
 * 打开着的顶栏（同电脑版 `render_term_head`）：主机，后面淡色的哪一个、地址、经由哪台（`via`，`tip` 是从头写全的），
 * 能换的视图，按钮，详情，更多。`flip`：给换视图；`mark`、`tools`、`own` 依次在换视图的前面、后面和详情的后面。
 */
export function PaneHead(props: {
  host: string;
  n: number;
  view: S.ViewId;
  name: string;
  label: string;
  address: string;
  way?: S.HostWay;
  flip: boolean;
  via?: string;
  tip?: string;
  mark?: ComponentChildren;
  tools?: ComponentChildren;
  /** 有没有详情 */
  detail: boolean;
  own?: ComponentChildren;
  more: () => MenuEntry[];
}) {
  const { host, n, view, name, label, address } = props;
  const views = props.way?.views ?? [];
  const open = narrow.value ? S.detailDrawer : S.showDetail;
  const more = [label, narrow.value ? "" : address, props.via].filter(Boolean).join(" · ");
  return (
    <div class="hd thead">
      {narrow.value && <Back to="/ssh" />}
      <span class="tcrumb">
        <b>{name}</b>
        <span title={props.tip}>{more}</span>
      </span>
      {props.mark}
      {props.flip && views.length > 1 && (
        <span class="seg">
          {views.map((one) => (
            <button key={one.id} class={one.id === view ? "on" : ""} onClick={() => one.id !== view && S.switchView(host, n, one.id)}>
              {one.name}
            </button>
          ))}
        </span>
      )}
      {props.tools}
      {props.detail && (
        <button class={`ib ${open.value ? "on" : ""}`} title={t("详情")} onClick={() => (open.value = !open.value)}>
          <Icon name="panelR" />
        </button>
      )}
      {props.own}
      <button class="ib" title={t("更多")} onClick={(event) => menu(event.currentTarget, props.more())}>
        <Icon name="more" />
      </button>
    </div>
  );
}

/** 「编辑主机…」：自己加的才有。 */
export function editEntry(host: string): MenuEntry[] {
  if (!S.headOf(host)?.own) return [];
  return [{ text: t("编辑主机…"), run: () => go(`/ssh/edit/${encodeURIComponent(host)}`) }];
}

/** 左栏一行的菜单，也是终端顶栏的「更多」。 */
export function rowMenu(row: S.TermRow, hostName: string): MenuEntry[] {
  if (!S.isTerm(row)) {
    return [
      { text: t("重新连接"), run: () => void S.reopen(row) },
      ...editEntry(row.host),
      { sep: true },
      { text: t("关闭连接"), run: () => void S.closeView(row.host, row.number) },
    ];
  }
  return [
    { text: t("重命名…"), disabled: !row.term, run: () => void S.renameTerm(row) },
    { text: t("新建终端"), run: () => S.newTerminal(row.host) },
    { text: t("记录输出"), on: Boolean(row.record), disabled: !row.term || (row.state !== "connected" && !row.record), run: () => void S.toggleRecord(row) },
    { sep: true },
    { text: t("重新连接"), disabled: row.state !== "failed" && row.state !== "lost", run: () => void S.reconnect(row) },
    ...editEntry(row.host),
    { text: t("结束终端"), run: () => void S.endTerm(row, hostName) },
  ];
}

/** 右边没有要看的了：一句话，窄屏上能回去。 */
export function Gone(props: { text: string; children?: ComponentChildren }) {
  return (
    <div class="spane">
      {narrow.value && (
        <div class="hd">
          <Back to="/ssh" />
        </div>
      )}
      <div class="empty sgone">
        <span>{props.text}</span>
        {props.children}
      </div>
    </div>
  );
}

/** 选连接路径的小按钮（同电脑版 `route::picker`）：菜单最窄 240、最高 360，名称下面一行上次的结果，直连前隔开。 */
export function RoutePicker(props: { choices: S.RouteChoice[]; now: string | null; onPick: (value: string | null) => void }) {
  const shown = props.choices.find((one) => (one.value ?? null) === props.now)?.name ?? t("自动");
  const open = (event: MouseEvent) => {
    const items: MenuEntry[] = [];
    props.choices.forEach((choice, at) => {
      if (at > 0 && choice.value === "direct") items.push({ sep: true });
      items.push({
        text: choice.name,
        desc: choice.sub || undefined,
        on: (choice.value ?? null) === props.now,
        run: () => props.onPick(choice.value ?? null),
      });
    });
    menu(event.currentTarget as HTMLElement, items, { min: 240, max: 360, end: true });
  };
  return (
    <button class="srpick" onClick={open}>
      <span>{shown}</span>
      <Icon name="down" />
    </button>
  );
}

/** 详情里的路径链（同电脑版 `route::chain`）：本机 › 经的那台 › 跳板机 › 目标主机，一台一个小牌，能折行。 */
export function RouteChain(props: { stops: string[]; via: boolean }) {
  const last = props.stops.length - 1;
  return (
    <div class="srchain">
      {props.stops.map((name, at) => (
        <Fragment key={at}>
          {at > 0 && <i class="sep">›</i>}
          <span class={`nd ${at === last ? "to" : ""}`} title={name}>
            {at === 0 ? <Icon name="monitor" /> : at === 1 && props.via ? <Icon name="server" /> : null}
            <span>{name}</span>
          </span>
        </Fragment>
      ))}
    </div>
  );
}

/** 连接路径一站的样子：连上了、正在连、出错、还没到。 */
export type Mark = "done" | "now" | "bad" | "idle";

/** 连接路径（同电脑版 `chain`）：从发起连接的那台到目标，一台一行（名字，下面说明），两台之间一条竖线。`marks` 是连接中、
 * 连上后各站的样子。 */
export function Chain(props: { stops: [string, string][]; marks?: Mark[] }) {
  return (
    <div class="schain">
      {props.stops.map(([name, role], index) => {
        const mark = props.marks?.[index] ?? "idle";
        return (
          <div key={index}>
            <span class={`mk ${mark}`}>
              {mark === "now" ? <i class="spin" /> : <Icon name={mark === "done" ? "check" : mark === "bad" ? "x" : index === 0 ? "monitor" : "server"} />}
            </span>
            <span class="nd">
              <b>{name}</b>
              {role && <small>{role}</small>}
            </span>
          </div>
        );
      })}
    </div>
  );
}

/** 表单里的下拉（同电脑版带 `dropdown_caret` 的按钮）：按钮写选着的（`sub` 是后面淡色的地址），点了弹菜单。 */
export function Pick(props: { text: string; sub?: string; items: () => MenuEntry[]; size?: { min?: number; max?: number } }) {
  return (
    <button type="button" class="btn sfpick" onClick={(event) => menu(event.currentTarget, props.items(), props.size)}>
      <span>{props.text}</span>
      {props.sub && <code>{props.sub}</code>}
      <Icon name="down" />
    </button>
  );
}

/** 选跳板机的下拉（同电脑版 `jump_picker`）：`none` 是不选的那一项，`listed` 是能选的那一类叫什么。 */
export function JumpPick(props: { value: string; none: string; listed: string; jumps: { id: string; name: string; address: string }[]; onPick: (id: string) => void }) {
  const { value, none, jumps, onPick } = props;
  const chosen = jumps.find((one) => one.id === value);
  return (
    <Pick
      text={chosen?.name ?? none}
      sub={chosen?.address}
      size={{ min: 440 }}
      items={() => [
        { text: none, on: !chosen, run: () => onPick("") },
        { sep: true },
        ...(jumps.length === 0
          ? [{ text: t("暂无可选主机"), note: true } as MenuEntry]
          : [
              { text: props.listed, head: true } as MenuEntry,
              ...jumps.map((one): MenuEntry => ({ text: one.name, tail: <span class="mjaddr">{one.address}</span>, on: value === one.id, run: () => onPick(one.id) })),
            ]),
      ]}
    />
  );
}

/** 菜单里的一列分组：下级缩进。 */
export function groupItems(groups: { id: string; name: string; depth: number }[], now: string, pick: (id: string) => void): MenuEntry[] {
  return [
    { text: t("未分组"), on: now === "", run: () => pick("") },
    ...(groups.length > 0 ? [{ sep: true } as MenuEntry] : []),
    ...groups.map(
      (one): MenuEntry => ({
        text: one.name,
        lead: <span style={{ width: `${one.depth * 16}px`, flex: "none" }} />,
        on: now === one.id,
        run: () => pick(one.id),
      }),
    ),
  ];
}

/** 连接图：一条路径一行，各站之间的连线标出连到哪了（同桌面端）。 */
export function Graph(props: { rows: S.GraphRow[] }) {
  return (
    <div class="sgraph">
      {props.rows.map((row, index) => (
        <div key={index} class="wrow">
          {row.label && <span class={`gl ${row.dim ? "gl-dim" : ""}`}>{row.label}</span>}
          <span class="gline">
            {row.stops.map((stop, at) => {
              const reached = row.links.slice(0, at).every((leg) => leg === "ok");
              const kind = at === 0 ? "org" : reached ? "got" : "ahead";
              const icon = at === 0 ? "monitor" : stop.machine ? "server" : null;
              const leg = row.links[at - 1] ?? "idle";
              return (
                <Fragment key={at}>
                  {at > 0 && (
                    <i class={`wire ${leg}`}>
                      {leg === "bad" && (
                        <b>
                          <Icon name="x" />
                        </b>
                      )}
                    </i>
                  )}
                  <span class={`nd ${kind}`} title={stop.name}>
                    {icon && <Icon name={icon} />}
                    <span>{stop.name}</span>
                  </span>
                </Fragment>
              );
            })}
          </span>
          <span class={`gr ${row.bad ? "bad" : ""}`} title={row.result}>
            {row.result}
          </span>
        </div>
      ))}
    </div>
  );
}
