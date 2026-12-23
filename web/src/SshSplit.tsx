// 并排：2～4 个终端排在一起；「同时输入」开着时，在一个里敲的字也送进其余几个。主机页按住 Ctrl 多选后的
// 面板（并排打开、全部连接、运行快捷命令）也在这里（同电脑版 fr-ssh/src/ssh/split.rs）。
import { useMemo, useRef, useState } from "preact/hooks";
import { Back } from "./Head";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { Chip, DOT } from "./RemoteParts";
import { Cover } from "./SshPage";
import * as S from "./sshState";
import { Queue, useTermDrop } from "./SshFiles";
import { SnippetMenu } from "./SshTools";
import { go, narrow, tick } from "./state";
import { type Exit, mirror, TermView } from "./Term";
import { menu, type MenuEntry } from "./ui";

/** 转到终端 `key`（替换历史：并排里换着看不算一步）。 */
function show(key: string): void {
  const row = S.rowOf(key);
  if (row) go(S.termPath(row.host, row.number), true);
}

/** 「并排」点开的菜单：别的终端，点一个和眼前的排到一起；并排着时是加进来、拿出去，最后一项「取消并排」。 */
export function splitMenu(anchor: HTMLElement, shown: string): void {
  const splitting = S.splitting(shown);
  const full = splitting && S.split.value.length >= S.SPLIT_MAX;
  const items: MenuEntry[] = [];
  for (const host of S.termHosts.value) {
    for (const row of host.terms) {
      const key = S.keyOf(row.host, row.number);
      if (!S.isTerm(row) || (!splitting && key === shown)) continue;
      const on = splitting && S.split.value.includes(key);
      items.push({
        text: `${host.name} / ${row.label}`,
        on,
        disabled: full && !on,
        run: () => {
          const next = S.toggleSplit(shown, key);
          if (next !== shown) show(next);
        },
      });
    }
  }
  if (items.length === 0) items.push({ text: t("暂无其他终端"), disabled: true });
  if (splitting) items.push({ sep: true }, { text: t("取消并排"), run: S.endSplit });
  menu(anchor, items);
}

/** 顶栏的「并排」：平时只有图标，并排着时写出字来。 */
export function SplitButton(props: { shown: string }) {
  const splitting = S.splitting(props.shown);
  return (
    <button
      class={splitting ? "btn on" : "ib"}
      title={splitting ? undefined : t("并排")}
      onClick={(event) => splitMenu(event.currentTarget, props.shown)}
    >
      <Icon name="cols" />
      {splitting && t("并排")}
    </button>
  );
}

/** 并排着的几个终端；`shown` 是左栏选着的那个。 */
export function SplitView(props: { shown: string }) {
  void tick.value;
  const [focused, setFocused] = useState<string | null>(null);
  const panes = S.split.value.flatMap((key) => {
    const row = S.rowOf(key);
    return row ? [{ key, row }] : [];
  });
  // 一台主机只并排着一个终端时只写主机名
  const label = (row: S.TermRow) =>
    panes.filter((pane) => pane.row.host === row.host).length === 1 ? S.hostName(row.host) : `${S.hostName(row.host)} / ${row.label}`;
  const broadcast = S.broadcast.value;
  // 快捷命令：同时输入时各个都运行，平时只在眼前这个里
  const terms = panes
    .filter((pane) => pane.row.state === "connected" && (broadcast || pane.key === props.shown))
    .map((pane) => pane.row.term);
  const live = panes.filter((pane) => pane.row.state === "connected").map((pane) => pane.row.term);
  return (
    <div class="spane">
      <div class="hd thead">
        {narrow.value && <Back to="/ssh" />}
        <span class="tt" title={panes.map((pane) => label(pane.row)).join(t("、"))}>
          {panes.map((pane) => label(pane.row)).join(t("、"))}
        </span>
        <span class="sp" />
        <SplitButton shown={props.shown} />
        <button class={`btn ${broadcast ? "on" : ""}`} onClick={() => (S.broadcast.value = !broadcast)}>
          <Icon name="kbd" />
          {t("同时输入")}
        </button>
        <SnippetMenu terms={terms} disabled={terms.length === 0} />
      </div>
      <div class={`sgrid n${panes.length}`}>
        {panes.map((pane) => (
          <SplitCell
            key={pane.key}
            pane={pane}
            label={label(pane.row)}
            shown={props.shown}
            // 同时输入时，敲的字各个都收得到：都亮
            lit={focused === pane.key || (broadcast && focused !== null)}
            others={broadcast ? live.filter((term) => term !== pane.row.term) : []}
            focus={(on) => setFocused(on ? pane.key : (now) => (now === pane.key ? null : now))}
          />
        ))}
      </div>
      {[...new Set(panes.map((pane) => pane.row.host))].map((host) => (
        <Queue key={host} host={host} />
      ))}
    </div>
  );
}

function SplitCell(props: {
  pane: { key: string; row: S.TermRow };
  label: string;
  shown: string;
  lit: boolean;
  others: string[];
  focus: (on: boolean) => void;
}) {
  const { key, row } = props.pane;
  const page = S.termPage(key);
  const brief = useRef<S.Brief | null>(null);
  // 一开始就是结束的：只看，免得 kuaid 看过就不留
  const watch = useMemo(() => page != null && !["connected", "connecting"].includes(page.state), [page?.term]);
  const out = (event: MouseEvent) => {
    event.stopPropagation();
    const next = S.toggleSplit(props.shown, key);
    if (next !== props.shown) show(next);
  };
  const exit = (ended: Exit) => {
    if (!page) return;
    const name = page.named ? page.label : "";
    if (!S.streamEnded(key, page.term, name, brief.current, ended)) return;
    if (key === props.shown) S.leave(row);
    else S.unsplit(key);
  };
  const others = props.others;
  // 文件拖到这一格上：传到它所在的目录
  const drop = useTermDrop(row.host, page?.term ?? "", page?.state === "connected");
  return (
    <div
      {...drop.handlers}
      class={`scell ${props.lit ? "lit" : ""} ${key === props.shown ? "on" : ""}`}
      onMouseDown={() => key !== props.shown && show(key)}
      onFocusIn={() => props.focus(true)}
      onFocusOut={() => props.focus(false)}
    >
      <div class="scell-hd">
        <Chip color={S.headOf(row.host)?.color ?? ""} size={16} way={S.headOf(row.host)?.way} />
        <span class="tt" title={props.label}>
          {props.label}
        </span>
        <i class={`sd ${DOT[row.state]}`} />
        <button class="ib sm" title={t("移出并排")} onMouseDown={(event) => event.stopPropagation()} onClick={out}>
          <Icon name="x" />
        </button>
      </div>
      {page ? (
        <TermView
          key={page.term}
          id={page.term}
          watch={watch}
          head={() => null}
          ssh
          quiet={key !== props.shown || S.side.keep}
          onSsh={(next) => (brief.current = next)}
          onExit={exit}
          onTyped={others.length > 0 ? (data) => others.forEach((term) => mirror(term, data)) : undefined}
        >
          <Cover page={page} row={{ ...row, term: page.term }} />
          {drop.tip}
        </TermView>
      ) : (
        <div class="termwrap still">
          <div class="empty in">
            <i class="spin" />
          </div>
        </div>
      )}
    </div>
  );
}

/** 主机页多选了几台时右边的面板。 */
export function PicksPanel() {
  void tick.value;
  const ids = S.picks.value;
  const hosts = ids.flatMap((id) => S.headOf(id) ?? []);
  // 只有打开就是终端的能并排
  const able = ids.filter(S.opensTerm).length;
  const over = able > S.SPLIT_MAX;
  const terms = S.liveTerms(ids);
  return (
    <div class="sdet">
      <div class="sdh">
        <div class="t">
          <b>{tf("已选 {n} 台", { n: hosts.length })}</b>
        </div>
        <button
          class="ib"
          title={t("取消选择")}
          onClick={() => {
            S.picks.value = [];
            S.picked.value = null;
          }}
        >
          <Icon name="x" />
        </button>
      </div>
      <div class="dbody">
        {hosts.map((host) => (
          <div key={host.id} class="spick">
            <Chip color={host.color} size={18} way={host.way} />
            <span title={host.name}>{host.name}</span>
          </div>
        ))}
      </div>
      <div class="bs col">
        <button class="btn pri" disabled={over || able < 2} title={able < 2 ? t("至少需要 2 台能打开终端的主机") : undefined} onClick={() => S.openBeside(ids)}>
          <Icon name="cols" />
          {t("并排打开")}
        </button>
        {over && <small class="snote">{tf("最多并排 {n} 台。", { n: S.SPLIT_MAX })}</small>}
        <button class="btn" onClick={() => S.connectAll(ids)}>
          {t("全部连接")}
        </button>
        <SnippetMenu terms={terms} label={t("运行快捷命令")} disabled={terms.length === 0} />
      </div>
    </div>
  );
}
