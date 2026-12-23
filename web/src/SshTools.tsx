// SSH 页的端口转发、快捷命令、密钥（同电脑版 fr-ssh/src/ssh/forwards.rs、snippets.rs、keys.rs，共用的样子同
// table.rs）。端口转发由这台主机开着；网页能生成、导入、安装密钥，读不出私钥。
import { computed, signal } from "@preact/signals";
import { Fragment, type ComponentChildren } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import { bytes } from "./conn";
import { Back } from "./Head";
import { Icon } from "./icons";
import { lang, t, tf } from "./i18n";
import * as S from "./sshState";
import { call, connection, core, generation, go, narrow, servers, tick } from "./state";
import { autofocus, confirm, fail, menu, Popup, reason, say, Switch, type MenuEntry } from "./ui";
import { SyncButton } from "./SshSync";

interface Store {
  hosts?: { id: string; name: string; run?: string; connect?: object }[];
  snippets?: { id: string; name: string; command: string }[];
  forwards?: { id: string; on?: boolean; client?: boolean }[];
  keys?: ({ id: string; name: string } & Record<string, unknown>)[];
}

function store(): Store {
  return JSON.parse(core()?.store() ?? "{}") as Store;
}

/** 用 SSH 连的主机：端口转发经它们、公钥装到它们上面；插件连的不算。 */
function sshHosts() {
  return (store().hosts ?? []).filter((one) => !one.connect);
}

function stamp(): [number, number] {
  return [Date.now(), Math.floor(Math.random() * 0x10000)];
}

/** 没成：说一声，不自己消失（同电脑版 `complain`）。 */
function complain(text: string): void {
  say({ text, sticky: true });
}

/** 开着的端口转发几条（左栏的数字）。 */
export const forwardCount = computed(() => {
  void tick.value;
  void setting.value;
  return (store().forwards ?? []).filter((forward) => !forward.client && (setting.value[forward.id] ?? forward.on)).length;
});

// ---------- 三页共用（同电脑版 table.rs） ----------

/** 页顶一行：标题、数量、保存在哪台（网页看的总是这台主机上的），按钮接在后面。 */
function PageHead(props: { title: string; count: string; kept?: boolean; children?: ComponentChildren }) {
  return (
    <div class="ssht-head">
      {narrow.value && <Back to="/ssh" />}
      <b>{props.title}</b>
      <span class="ssht-n">{props.count}</span>
      {props.kept && (
        <span class="ssht-kept">
          <Icon name="server" />
          {tf("保存在 {home}", { home: S.origin() })}
        </span>
      )}
      <span class="sp" />
      {props.children}
    </div>
  );
}

/** 几选一（同电脑版 `table::segments`）。 */
function Segments<T extends string>(props: { items: [T, string, boolean?][]; now: T; pick: (value: T) => void; title?: string }) {
  return (
    <span class="ssht-segs">
      {props.items.map(([value, label, off]) => (
        <button
          key={value}
          class={props.now === value ? "on" : ""}
          disabled={off}
          title={off ? props.title : undefined}
          onClick={() => props.now !== value && props.pick(value)}
        >
          {label}
        </button>
      ))}
    </span>
  );
}

/** 表头（同电脑版 `table::header`）：各列和表格行同宽。 */
function Header(props: { cols: [string, string][] }) {
  return (
    <div class="ssht-th">
      {props.cols.map(([cls, label], index) => (
        <span key={index} class={cls}>
          {label}
        </span>
      ))}
    </div>
  );
}

/** 名称一格：前面一个图标，名字加粗，后面可以跟小标。 */
function NameCell(props: { icon: string; tone?: string; name: string; children?: ComponentChildren }) {
  return (
    <span class="ssht-name">
      <Icon name={props.icon} class={props.tone} />
      <b title={props.name}>{props.name}</b>
      {props.children}
    </span>
  );
}

/** 按钮上的转圈（同电脑版按钮的 `loading`）。 */
function Busy() {
  return <i class="spin sm" />;
}

// ---------- 端口转发 ----------

type Kind = "local" | "remote" | "dynamic";

export interface ForwardRow {
  id: string;
  label: string;
  name: string;
  kind: Kind;
  kind_name: string;
  host: string;
  port: number;
  target: string;
  client: boolean;
  on: boolean;
  hops: [string, string][];
}

interface Draft {
  id: string;
  name: string;
  host: string;
  kind: Kind;
  port: string;
  target: string;
  /** 监听在打开它的电脑上（改的那条原来就是的；网页建不了） */
  client: boolean;
}

/** 隔多久问一遍各条连上没有（同电脑版 `POLL`） */
const POLL = 1500;
/** 各条现在连上没有（`ssh.forward.states`）：id → 在转发、没连上的原因 */
const states = signal<Record<string, { on: boolean; reason?: string }>>({});
const asked = signal(false);
/** 正在开、关的（等主机答复）：要它开还是关 */
const setting = signal<Record<string, boolean>>({});
/** 在看各条状态的地方有几处（转发页、详情面板）：有人看就隔一会儿问一遍 */
let watchers = 0;
let timer = 0;

function askStates(): void {
  void call<{ items: { id: string; on?: boolean; reason?: string }[] }>("ssh.forward.states").then(
    (got) => {
      states.value = Object.fromEntries(got.items.map((item) => [item.id, { on: item.on ?? false, reason: item.reason }]));
      asked.value = true;
    },
    () => undefined,
  );
}

/** 这个组件显示着时，各条转发的状态隔一会儿问一遍（几处同时看也只问一份）。 */
export function useForwardStates(): void {
  const round = generation.value;
  useEffect(() => {
    watchers += 1;
    askStates();
    if (watchers === 1) timer = window.setInterval(askStates, POLL);
    return () => {
      watchers -= 1;
      if (watchers === 0) window.clearInterval(timer);
    };
  }, [round]);
}

/** 主机 `host` 的端口转发（各条的样子同转发页）。 */
export function forwardsOf(host: string): ForwardRow[] {
  const board = core();
  if (!board) return [];
  return (JSON.parse(board.ssh_forwards(S.origin())) as ForwardRow[]).filter((row) => row.host === host);
}

/** 开关拨在哪边：正在开、关的照要的，不然照存着的。 */
export function forwardWanted(row: ForwardRow): boolean {
  return setting.value[row.id] ?? row.on;
}

/** 一条转发现在的情况（同电脑版 `forward_light`）：文字和色调（`ok`、`bad`、`ing`、空的是没开）。 */
export function forwardLight(row: ForwardRow): { text: string; tone: string } {
  // 监听在打开它的电脑上的：由那边开，这里不显示
  if (row.client) return { text: "", tone: "" };
  const want = setting.value[row.id];
  if (want !== undefined) return want ? { text: t("正在连接"), tone: "ing" } : { text: "", tone: "" };
  if (!row.on) return { text: "", tone: "" };
  const state = states.value[row.id];
  if (state?.on) return { text: t("转发中"), tone: "ok" };
  if (state?.reason) return { text: state.reason, tone: "bad" };
  // 还没问到的先当它在连；问到了却没有它：主机没在转发
  if (!state && asked.value) return { text: t("未转发"), tone: "bad" };
  return { text: t("正在连接"), tone: "ing" };
}

/** 开、关一条（失败了照样拨回去，说一声）。 */
export async function toggleForward(row: ForwardRow, on: boolean): Promise<void> {
  if (setting.value[row.id] !== undefined) return;
  setting.value = { ...setting.value, [row.id]: on };
  const { [row.id]: _, ...rest } = states.value;
  states.value = rest;
  try {
    await call(on ? "ssh.forward.start" : "ssh.forward.stop", { id: row.id });
    // 下一次问到之前先当它在连
    if (on) states.value = { ...states.value, [row.id]: { on: false } };
  } catch (err) {
    complain(reason(err));
  } finally {
    const { [row.id]: _, ...left } = setting.value;
    setting.value = left;
  }
}

/** 「添加端口转发」：到转发页，添加的那一块预选这台主机。 */
export const forwardFor = signal<string | null>(null);

/** 经过的几台写成一行：`atlas:8080 → web-01 → 127.0.0.1:80`（提示里用）。 */
export function hopsText(hops: [string, string][]): string {
  return hops
    .map(([name, value]) => (value.startsWith(":") ? `${name}${value}` : value ? `${name} → ${value}` : name))
    .join(" → ");
}

/** 路径：每一台一个小牌，监听的一端标出来（同电脑版 `render_path`）。 */
export function HopChips(props: { hops: [string, string][] }) {
  return (
    <span class="sshf-path" title={hopsText(props.hops)}>
      {props.hops.map(([name, value], at) => (
        <Fragment key={at}>
          {at > 0 && <Icon name="right" class="sshf-arrow" />}
          <span class={`sshf-hop ${at === 0 ? "listen" : ""}`}>
            <b>{name}</b>
            {value && <span>{value}</span>}
          </span>
        </Fragment>
      ))}
    </span>
  );
}

const KINDS: Kind[] = ["local", "remote", "dynamic"];

function kindName(kind: Kind): string {
  return kind === "local" ? t("本地") : kind === "remote" ? t("远程") : t("动态");
}

/** 添加、编辑的那一块（同电脑版 `render_forward_draft`）：两排，第二排是路径预览。 */
function ForwardDraft(props: { draft: Draft; set: (draft: Draft | null) => void }) {
  const { draft, set } = props;
  const hosts = sshHosts();
  const board = core();
  const form = { id: draft.id, name: draft.name.trim(), host: draft.host, kind: draft.kind, port: Number(draft.port.trim()) || 0, target: draft.target, client: draft.client, on: false };
  const valid = /^\d+$/.test(draft.port.trim()) && form.port <= 65535;
  const hops = valid && board ? (JSON.parse(board.ssh_forward_check(JSON.stringify(form), S.origin()) ?? "null") as [string, string][] | null) : null;
  const save = async () => {
    if (!board || !hops) return;
    const [millis, salt] = stamp();
    let op: object;
    try {
      op = JSON.parse(board.ssh_forward_save(JSON.stringify(form), millis, salt)) as object;
    } catch (err) {
      fail(reason(err));
      return;
    }
    // 改了的那条：问到的情况是照旧设置的，不留
    if (draft.id) {
      const { [draft.id]: _, ...rest } = states.value;
      states.value = rest;
    }
    if (await S.apply([op])) set(null);
  };
  const enter = (event: KeyboardEvent) => event.key === "Enter" && !event.isComposing && void save();
  const picked = hosts.find((one) => one.id === draft.host);
  return (
    <div class="ssht-add rows">
      <div class="ssht-line">
        <input
          class="field sshf-nm"
          ref={autofocus}
          placeholder={t("名称")}
          value={draft.name}
          onInput={(event) => set({ ...draft, name: event.currentTarget.value })}
          onKeyDown={enter}
        />
        <Popup
          align="left"
          class="ssht-menu"
          button={(open, toggle) => (
            <button class={`btn ${open ? "on" : ""}`} onClick={toggle}>
              {picked?.name ?? t("选择主机")}
              <Icon name="down" class="cv" />
            </button>
          )}
        >
          {(close) =>
            hosts.length === 0 ? (
              <button class="mi" disabled>
                <span class="mt">{t("暂无主机")}</span>
              </button>
            ) : (
              hosts.map((one) => (
                <button
                  key={one.id}
                  class="mi"
                  onClick={() => {
                    close();
                    set({ ...draft, host: one.id });
                  }}
                >
                  <span class="mt">{one.name}</span>
                  {one.id === draft.host && <Icon name="check" class="tick" />}
                </button>
              ))
            )
          }
        </Popup>
        <Segments items={KINDS.map((kind) => [kind, kindName(kind)])} now={draft.kind} pick={(kind) => set({ ...draft, kind })} />
        {/* 监听在哪（同电脑版别的主机的窗口）：网页在这台电脑上监听不了 */}
        {draft.kind !== "remote" && (
          <span class="sshf-listen">
            <span>{t("监听")}</span>
            <Segments
              items={[
                ["here", t("本机"), true],
                ["home", S.origin()],
              ]}
              now={draft.client ? "here" : "home"}
              pick={() => undefined}
              title={t("网页端无法执行此操作")}
            />
          </span>
        )}
        <input
          class="field sshf-port"
          inputMode="numeric"
          placeholder={t("端口")}
          value={draft.port}
          onInput={(event) => set({ ...draft, port: event.currentTarget.value })}
          onKeyDown={enter}
        />
        {draft.kind === "dynamic" ? (
          <span class="sshf-socks">SOCKS5</span>
        ) : (
          <input
            class="field sshf-target"
            placeholder={t("目标（地址:端口）")}
            value={draft.target}
            onInput={(event) => set({ ...draft, target: event.currentTarget.value })}
            onKeyDown={enter}
          />
        )}
      </div>
      <div class="ssht-line">
        {hops && <HopChips hops={hops} />}
        <span class="sp" />
        <button class="btn" onClick={() => set(null)}>
          {t("取消")}
        </button>
        <button class="btn pri" disabled={!hops} onClick={() => void save()}>
          {draft.id ? t("保存") : t("添加")}
        </button>
      </div>
    </div>
  );
}

/** 转发的情况那一格（同电脑版 `render_forward_row` 的 `state`）。 */
function ForwardState(props: { row: ForwardRow }) {
  const now = forwardLight(props.row);
  return (
    <span class="sshf-st">
      {now.tone === "ing" && (
        <>
          <Busy />
          <span class="q">{now.text}</span>
        </>
      )}
      {now.tone === "ok" && (
        <>
          <i class="sshf-dot" />
          <span class="q">{now.text}</span>
        </>
      )}
      {now.tone === "bad" && (
        <>
          <span class="bad" title={now.text}>
            {now.text}
          </span>
          <button class="ib" title={t("重试")} onClick={() => void toggleForward(props.row, true)}>
            <Icon name="rotate" />
          </button>
        </>
      )}
    </span>
  );
}

export function ForwardsPage() {
  void tick.value;
  void lang.value;
  const board = core();
  const rows = board ? (JSON.parse(board.ssh_forwards(S.origin())) as ForwardRow[]) : [];
  const [draft, setDraft] = useState<Draft | null>(null);
  useForwardStates();
  // 从详情面板「添加端口转发」来的：开一块预选那台
  useEffect(() => {
    const preset = forwardFor.value;
    if (preset === null) return;
    forwardFor.value = null;
    setDraft({ id: "", name: "", host: preset, kind: "local", port: "", target: "", client: false });
  }, [forwardFor.value]);
  const remove = async (row: ForwardRow) => {
    const ok = await confirm({
      title: tf("删除端口转发 {name}？", { name: row.label }),
      body: row.on ? t("正在转发的连接将断开。") : t("此操作无法撤销。"),
      action: t("删除"),
      danger: true,
    });
    if (ok) await S.apply([{ op: "remove_forward", id: row.id }]);
  };
  const edit = (row: ForwardRow) =>
    setDraft({ id: row.id, name: row.name, host: row.host, kind: row.kind, port: String(row.port), target: row.target, client: row.client });
  const forwardMenu = (row: ForwardRow): MenuEntry[] => [
    { text: t("编辑"), run: () => edit(row) },
    { sep: true },
    { text: t("删除…"), run: () => void remove(row) },
  ];
  const enabled = rows.filter((row) => !row.client && forwardWanted(row)).length;
  return (
    <div class="ssht">
      <PageHead title={t("端口转发")} count={tf("已启用 {n} 条", { n: enabled })} kept>
        <button class="btn pri" onClick={() => setDraft({ id: "", name: "", host: "", kind: "local", port: "", target: "", client: false })}>
          <Icon name="plus" />
          {t("添加…")}
        </button>
      </PageHead>
      {draft && <ForwardDraft key={draft.id || "new"} draft={draft} set={setDraft} />}
      {rows.length === 0 ? (
        <div class="ssht-empty">{t("暂无端口转发")}</div>
      ) : (
        <>
          <Header
            cols={[
              ["sshf-c1", t("名称")],
              ["sshf-c2", t("类型")],
              ["sshf-c3", t("路径")],
              ["sshf-c4", ""],
              ["sshf-c5", ""],
            ]}
          />
          <div class="ssht-body">
            {rows.map((row) => (
              <div key={row.id} class="ssht-row" onContextMenu={(event) => menu(event, forwardMenu(row))}>
                <span class="sshf-c1">
                  <NameCell icon="arrowLR" name={row.label} />
                </span>
                <span class="sshf-c2 q">{row.kind_name}</span>
                <span class="sshf-c3">
                  <HopChips hops={row.hops} />
                </span>
                <span class="sshf-c4">
                  <ForwardState row={row} />
                </span>
                <span class="sshf-c5">
                  {row.client ? (
                    <span title={t("此转发监听在打开它的电脑上，只能在该电脑的 Kuai 中开始")}>
                      <Switch on={false} label={row.label} disabled onChange={() => undefined} />
                    </span>
                  ) : (
                    <Switch on={forwardWanted(row)} label={row.label} onChange={(on) => void toggleForward(row, on)} />
                  )}
                  <button class="ib" title={t("更多")} onClick={(event) => menu(event.currentTarget, forwardMenu(row))}>
                    <Icon name="more" />
                  </button>
                </span>
              </div>
            ))}
          </div>
        </>
      )}
    </div>
  );
}

// ---------- 快捷命令 ----------

/** 能运行命令的终端：各台主机第一个连着的（同电脑版 `snippet_targets`）。 */
function targets(): { host: string; name: string; term: string; number: number }[] {
  return S.termHosts.value.flatMap((host) => {
    const row = host.terms.find((one) => one.state === "connected");
    return row ? [{ host: host.id, name: host.name, term: row.term, number: row.number }] : [];
  });
}

/** 送进终端并回车。 */
function runIn(term: string, command: string): void {
  connection()?.send("term.input", { term }, bytes(`${command.trimEnd()}\r`));
}

async function removeSnippet(snippet: { id: string; name: string }): Promise<void> {
  const used = (store().hosts ?? []).filter((host) => host.run === snippet.id).length;
  const ok = await confirm({
    title: tf("删除快捷命令 {name}？", { name: snippet.name }),
    body: used ? tf("{n} 台主机的「连接后运行」将清空。", { n: used }) : undefined,
    action: t("删除"),
    danger: true,
  });
  if (ok) await S.apply([{ op: "remove_snippet", id: snippet.id }]);
}

interface SnippetDraft {
  id: string;
  name: string;
  command: string;
}

/** 新建、编辑的那一行（同电脑版 `render_snippet_draft`）。 */
function SnippetDraftRow(props: { draft: SnippetDraft; set: (draft: SnippetDraft | null) => void }) {
  const { draft, set } = props;
  const ready = draft.name.trim() !== "" && draft.command.trim() !== "";
  const save = async () => {
    const board = core();
    if (!board || !ready) return;
    const [millis, salt] = stamp();
    const op = JSON.parse(board.ssh_snippet_save(draft.id, draft.name, draft.command, millis, salt)) as object;
    if (await S.apply([op])) set(null);
  };
  const enter = (event: KeyboardEvent) => event.key === "Enter" && !event.isComposing && void save();
  return (
    <div class="ssht-add">
      <input
        class="field sshs-nm"
        ref={autofocus}
        placeholder={t("名称")}
        value={draft.name}
        onInput={(event) => set({ ...draft, name: event.currentTarget.value })}
        onKeyDown={enter}
      />
      <input
        class="field ssht-grow"
        placeholder={t("命令")}
        value={draft.command}
        onInput={(event) => set({ ...draft, command: event.currentTarget.value })}
        onKeyDown={enter}
      />
      <button class="btn" onClick={() => set(null)}>
        {t("取消")}
      </button>
      <button class="btn pri" disabled={!ready} onClick={() => void save()}>
        {t("保存")}
      </button>
    </div>
  );
}

export function SnippetsPage() {
  void tick.value;
  void lang.value;
  const snippets = store().snippets ?? [];
  const live = targets();
  const [draft, setDraft] = useState<SnippetDraft | null>(null);
  return (
    <div class="ssht">
      <PageHead title={t("快捷命令")} count={String(snippets.length)} kept>
        <button class="btn pri" onClick={() => setDraft({ id: "", name: "", command: "" })}>
          <Icon name="plus" />
          {t("新建…")}
        </button>
      </PageHead>
      {draft && <SnippetDraftRow key={draft.id || "new"} draft={draft} set={setDraft} />}
      {snippets.length === 0 ? (
        <div class="ssht-empty">{t("暂无快捷命令")}</div>
      ) : (
        <>
          <Header
            cols={[
              ["sshs-c1", t("名称")],
              ["sshs-c2", t("命令")],
              ["sshs-c3", ""],
            ]}
          />
          <div class="ssht-body">
            {snippets.map((snippet) => {
              const items: MenuEntry[] = [
                { text: t("编辑"), run: () => setDraft({ ...snippet }) },
                { sep: true },
                { text: t("删除…"), run: () => void removeSnippet(snippet) },
              ];
              return (
                <div key={snippet.id} class="ssht-row" onContextMenu={(event) => menu(event, items)}>
                  <span class="sshs-c1">
                    <NameCell icon="zap" tone="warn" name={snippet.name} />
                  </span>
                  <span class="sshs-c2 ssht-mono" title={snippet.command}>
                    {snippet.command}
                  </span>
                  <span class="sshs-c3">
                    <Popup
                      class="ssht-menu"
                      button={(open, toggle) => (
                        <button class={`btn ${open ? "on" : ""}`} onClick={toggle}>
                          {t("运行")}
                          <Icon name="down" class="cv" />
                        </button>
                      )}
                    >
                      {(close) =>
                        live.length === 0 ? (
                          <button class="mi" disabled>
                            <span class="mt">{t("暂无已连接的主机")}</span>
                          </button>
                        ) : (
                          <>
                            {live.map((target) => (
                              <button
                                key={target.term}
                                class="mi"
                                onClick={() => {
                                  close();
                                  // 送进去，切到那个终端（同电脑版）
                                  runIn(target.term, snippet.command);
                                  go(S.termPath(target.host, target.number));
                                }}
                              >
                                <span class="mt">{target.name}</span>
                              </button>
                            ))}
                            <div class="psep" />
                            <button
                              class="mi"
                              onClick={() => {
                                close();
                                for (const target of live) runIn(target.term, snippet.command);
                              }}
                            >
                              <span class="mt">{t("全部已连接的主机")}</span>
                            </button>
                          </>
                        )
                      }
                    </Popup>
                    <button class="ib" title={t("更多")} onClick={(event) => menu(event.currentTarget, items)}>
                      <Icon name="more" />
                    </button>
                  </span>
                </div>
              );
            })}
          </div>
        </>
      )}
    </div>
  );
}

/**
 * 「快捷命令」（同电脑版 `snippet_menu`）：点一条送进终端 `terms`（并排同时输入、主机页多选时是几个）；最后一项去
 * 快捷命令页。没有能送的终端（或 `disabled`）时各条灰着，菜单照样能打开。`label`：按钮上写字。
 */
export function SnippetMenu(props: { terms: string[]; label?: string; disabled?: boolean }) {
  void tick.value;
  const snippets = store().snippets ?? [];
  const off = props.disabled || props.terms.length === 0;
  return (
    <Popup
      class="ssht-menu"
      button={(open, toggle) =>
        props.label ? (
          <button class={`btn ${open ? "on" : ""}`} onClick={toggle}>
            <Icon name="zap" />
            {props.label}
          </button>
        ) : (
          <button class={`ib ${open ? "on" : ""}`} title={t("快捷命令")} onClick={toggle}>
            <Icon name="zap" />
          </button>
        )
      }
    >
      {(close) => (
        <>
          {snippets.map((snippet) => (
            <button
              key={snippet.id}
              class="mi"
              disabled={off}
              onClick={() => {
                close();
                for (const term of props.terms) runIn(term, snippet.command);
              }}
            >
              <span class="mt">{snippet.name}</span>
            </button>
          ))}
          {snippets.length > 0 && <div class="psep" />}
          <button
            class="mi"
            onClick={() => {
              close();
              go("/ssh/snippets");
            }}
          >
            <span class="mt">{t("管理快捷命令…")}</span>
          </button>
        </>
      )}
    </Popup>
  );
}

// ---------- 密钥 ----------

interface KeyRow {
  id: string;
  name: string;
  kind: string;
  fingerprint: string;
  public: string;
  encrypted: boolean;
  used: number;
}

interface Scanned {
  server: string;
  keys: { name: string; kind: string; fingerprint: string }[];
}

/** 「未导入」：各台 `~/.ssh` 里指纹不在 Kuai 里的（读不出指纹的照列）；一把都不剩的那台不列（同电脑版 `loose`）。 */
function looseKeys(scan: Scanned[], rows: KeyRow[]): Scanned[] {
  const kept = (print: string) => print !== "" && rows.some((row) => row.fingerprint === print);
  return scan
    .map((machine) => ({ server: machine.server, keys: machine.keys.filter((key) => !kept(key.fingerprint)) }))
    .filter((machine) => machine.keys.length > 0);
}

/** 指纹那一格：没有（设了口令、又没有 .pub）写一道杠。 */
function Print(props: { print: string }) {
  return props.print ? (
    <span class="sshk-c3 ssht-mono" title={props.print}>
      {props.print}
    </span>
  ) : (
    <span class="sshk-c3 q">—</span>
  );
}

/** 一段的小标题（「未导入」「本机的 ~/.ssh」）。 */
function Section(props: { text: string; count?: number }) {
  return (
    <div class="sshk-sec">
      <span>{props.text}</span>
      {props.count !== undefined && <span>{props.count}</span>}
    </div>
  );
}

export function KeysPage() {
  void tick.value;
  void lang.value;
  const board = core();
  const rows = board ? (JSON.parse(board.ssh_keys()) as KeyRow[]) : [];
  const hosts = sshHosts();
  /** 各台 `~/.ssh` 里的；还没读到是 null */
  const [scan, setScan] = useState<Scanned[] | null>(null);
  const [scanError, setScanError] = useState("");
  const [making, setMaking] = useState<{ name: string; rsa: boolean; passphrase: string } | null>(null);
  const [saving, setSaving] = useState(false);
  const [installing, setInstalling] = useState<string[]>([]);
  const [adopting, setAdopting] = useState<string[]>([]);
  const [renaming, setRenaming] = useState<{ id: string; name: string } | null>(null);
  const turn = useRef(0);
  const round = generation.value;
  const rescan = () => {
    const mine = ++turn.current;
    setScan(null);
    setScanError("");
    void call<{ machines: Scanned[] }>("ssh.key.scan").then(
      (got) => mine === turn.current && setScan(got.machines),
      (err: unknown) => mine === turn.current && setScanError(reason(err)),
    );
  };
  useEffect(rescan, [round]);
  const generate = async () => {
    if (!making?.name.trim() || saving) return;
    setSaving(true);
    try {
      await call("ssh.key.create", { name: making.name.trim(), kind: making.rsa ? "rsa" : "ed25519", passphrase: making.passphrase });
      setMaking(null);
    } catch (err) {
      complain(reason(err));
    } finally {
      setSaving(false);
    }
  };
  // 可以连同 .pub 一起选（加了密的私钥读不出公钥，电脑版读的是旁边的 .pub）
  const importKey = () => {
    const picker = document.createElement("input");
    picker.type = "file";
    picker.multiple = true;
    picker.onchange = async () => {
      const files = Array.from(picker.files ?? []);
      const isPub = (one: File) => one.name.toLowerCase().endsWith(".pub");
      const file = files.find((one) => !isPub(one));
      if (!file) {
        if (files.length > 0) fail(t("请选择私钥文件（非 .pub）"));
        return;
      }
      const data = new Uint8Array(await file.arrayBuffer());
      if (data.length > 64 << 10 || !new TextDecoder().decode(data).includes("PRIVATE KEY")) {
        fail(t("所选文件不是私钥"));
        return;
      }
      const pub = files.find((one) => one.name === `${file.name}.pub`) ?? files.find(isPub);
      const line = pub && pub.size < 64 << 10 ? ((await pub.text()).split("\n")[0] ?? "").trim() : "";
      const live = connection();
      if (!live) return;
      setSaving(true);
      try {
        await live.call("ssh.key.import", { name: file.name, ...(line ? { public: line } : {}) }, data);
      } catch (err) {
        complain(reason(err));
      } finally {
        setSaving(false);
      }
    };
    picker.click();
  };
  const install = async (key: KeyRow, target: { id: string; name: string }) => {
    setInstalling((now) => [...now, key.id]);
    try {
      // 主机自己没选密钥的，kuaid 让它此后用这把
      const { used } = await call<{ used?: boolean }>("ssh.key.install", { key: key.id, host: target.id });
      const names = { key: key.name, host: target.name };
      say({ text: used ? tf("公钥 {key} 已安装到 {host}，此后用它登录", names) : tf("公钥 {key} 已安装到 {host}", names), info: true });
    } catch (err) {
      complain(tf("无法将公钥安装到 {host}：{err}", { host: target.name, err: reason(err) }));
    } finally {
      setInstalling((now) => {
        const at = now.indexOf(key.id);
        return at < 0 ? now : [...now.slice(0, at), ...now.slice(at + 1)];
      });
    }
  };
  const adopt = async (server: string, name: string) => {
    const at = `${server}\u0000${name}`;
    if (adopting.includes(at)) return;
    setAdopting((now) => [...now, at]);
    try {
      await call("ssh.key.adopt", { server, name });
    } catch (err) {
      complain(tf("无法导入 {name}：{err}", { name, err: reason(err) }));
    } finally {
      setAdopting((now) => now.filter((one) => one !== at));
    }
  };
  /** 改完名：`keep` 是确认（Enter、点别处），不然是取消（Esc）。留空不改。 */
  const finishRename = (keep: boolean) => {
    const now = renaming;
    if (!now) return;
    setRenaming(null);
    const key = (store().keys ?? []).find((one) => one.id === now.id);
    const name = now.name.trim();
    if (key && keep && name && name !== key.name) void S.apply([{ op: "put_key", key: { ...key, name } }]);
  };
  const keyMenu = (row: KeyRow): MenuEntry[] => [
    { text: t("重命名"), run: () => setRenaming({ id: row.id, name: row.name }) },
    { sep: true },
    {
      text: t("删除…"),
      run: async () => {
        const ok = await confirm({
          title: tf("删除密钥 {name}？", { name: row.name }),
          body: row.used
            ? tf("各台主机上的这把私钥一并删除，用它登录的 {n} 台主机不再指定密钥。", { n: row.used })
            : t("各台主机上的这把私钥一并删除。"),
          action: t("删除"),
          danger: true,
        });
        if (ok) await call("ssh.key.delete", { key: row.id }).catch((err: unknown) => complain(reason(err)));
      },
    },
  ];
  const dirName = (server: string) =>
    tf("{m} 的 ~/.ssh", { m: server ? (servers.value.find((one) => one.id === server)?.name ?? server) : S.origin() });
  const loose = scan ? looseKeys(scan, rows) : null;
  const nothing = loose !== null && loose.length === 0 && !scanError;
  return (
    <div class="ssht">
      <PageHead title={t("密钥|列表")} count={String(rows.length)}>
        <SyncButton />
        <button class="btn" disabled={saving} onClick={importKey}>
          {t("导入…")}
        </button>
        <button class="btn pri" onClick={() => setMaking({ name: "", rsa: false, passphrase: "" })}>
          <Icon name="plus" />
          {t("生成…")}
        </button>
      </PageHead>
      {making && (
        <div class="ssht-add">
          <input
            class="field sshs-nm"
            ref={autofocus}
            placeholder={t("名称")}
            value={making.name}
            onInput={(event) => setMaking({ ...making, name: event.currentTarget.value })}
            onKeyDown={(event) => event.key === "Enter" && !event.isComposing && void generate()}
          />
          <Segments
            items={[
              ["ed25519", "ED25519"],
              ["rsa", "RSA 4096"],
            ]}
            now={making.rsa ? "rsa" : "ed25519"}
            pick={(kind) => setMaking({ ...making, rsa: kind === "rsa" })}
          />
          <input
            class="field ssht-grow"
            type="password"
            autocomplete="new-password"
            placeholder={t("私钥口令（可选）")}
            value={making.passphrase}
            onInput={(event) => setMaking({ ...making, passphrase: event.currentTarget.value })}
            onKeyDown={(event) => event.key === "Enter" && !event.isComposing && void generate()}
          />
          <button class="btn" onClick={() => setMaking(null)}>
            {t("取消")}
          </button>
          <button class="btn pri" disabled={saving || !making.name.trim()} onClick={() => void generate()}>
            {saving && <Busy />}
            {t("生成")}
          </button>
        </div>
      )}
      {rows.length === 0 && nothing ? (
        <div class="ssht-empty">{t("暂无密钥")}</div>
      ) : (
        <>
          <Header
            cols={[
              ["sshk-c1", t("名称")],
              ["sshk-c2", t("类型")],
              ["sshk-c3", t("指纹")],
              ["sshk-c4", t("用于")],
              ["sshk-c5", ""],
            ]}
          />
          <div class="ssht-body">
            {rows.map((row) => {
              const busy = installing.includes(row.id);
              return (
                <div key={row.id} class="ssht-row" onContextMenu={(event) => menu(event, keyMenu(row))}>
                  <span class="sshk-c1">
                    {renaming?.id === row.id ? (
                      <input
                        class="field ssht-rename"
                        ref={(el) => {
                          if (el && document.activeElement !== el) {
                            el.focus();
                            el.select();
                          }
                        }}
                        placeholder={t("名称")}
                        value={renaming.name}
                        onInput={(event) => setRenaming({ id: row.id, name: event.currentTarget.value })}
                        onKeyDown={(event) => {
                          if (event.key === "Enter" && !event.isComposing) finishRename(true);
                          if (event.key === "Escape") {
                            event.stopPropagation();
                            finishRename(false);
                          }
                        }}
                        onBlur={() => finishRename(true)}
                      />
                    ) : (
                      <NameCell icon="keyRound" name={row.name}>
                        {row.encrypted && (
                          <span class="sshk-lock" title={t("有口令")}>
                            <Icon name="lock" />
                          </span>
                        )}
                      </NameCell>
                    )}
                  </span>
                  <span class="sshk-c2 q">{row.kind}</span>
                  <Print print={row.fingerprint} />
                  <span class="sshk-c4 q">{tf("{n} 台", { n: row.used })}</span>
                  <span class="sshk-c5">
                    <button class="ib" title={t("复制公钥")} onClick={() => void navigator.clipboard?.writeText(row.public)}>
                      <Icon name="copy" />
                    </button>
                    <Popup
                      class="ssht-menu"
                      button={(open, toggle) => (
                        <button class={`btn ${open ? "on" : ""}`} disabled={busy} onClick={toggle}>
                          {busy && <Busy />}
                          {t("安装到主机")}
                          <Icon name="down" class="cv" />
                        </button>
                      )}
                    >
                      {(close) =>
                        hosts.length === 0 ? (
                          <button class="mi" disabled>
                            <span class="mt">{t("暂无主机")}</span>
                          </button>
                        ) : (
                          hosts.map((one) => (
                            <button
                              key={one.id}
                              class="mi"
                              onClick={() => {
                                close();
                                void install(row, one);
                              }}
                            >
                              <span class="mt">{one.name}</span>
                            </button>
                          ))
                        )
                      }
                    </Popup>
                    <button class="ib" title={t("更多")} onClick={(event) => menu(event.currentTarget, keyMenu(row))}>
                      <Icon name="more" />
                    </button>
                  </span>
                </div>
              );
            })}
            {scanError ? (
              <>
                <Section text={t("未导入")} />
                <div class="sshk-err">
                  <span title={scanError}>{scanError}</span>
                  <button class="btn" onClick={rescan}>
                    {t("重试")}
                  </button>
                </div>
              </>
            ) : loose === null ? (
              <div class="sshk-wait">
                <Busy />
              </div>
            ) : (
              loose.length > 0 && (
                <>
                  <Section text={t("未导入")} count={loose.reduce((sum, machine) => sum + machine.keys.length, 0)} />
                  {loose.map((machine) => (
                    <Fragment key={machine.server}>
                      <Section text={dirName(machine.server)} />
                      {machine.keys.map((key) => {
                        const busy = adopting.includes(`${machine.server}\u0000${key.name}`);
                        return (
                          <div key={`${machine.server}:${key.name}`} class="ssht-row loose">
                            <span class="sshk-c1">
                              <NameCell icon="keyRound" name={key.name} />
                            </span>
                            <span class="sshk-c2">{key.kind}</span>
                            <Print print={key.fingerprint} />
                            <span class="sshk-c4" />
                            <span class="sshk-c5">
                              <button class="btn" disabled={busy} onClick={() => void adopt(machine.server, key.name)}>
                                {busy && <Busy />}
                                {t("导入")}
                              </button>
                            </span>
                          </div>
                        );
                      })}
                    </Fragment>
                  ))}
                </>
              )
            )}
          </div>
        </>
      )}
    </div>
  );
}
