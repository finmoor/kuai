// 几台主机之间的同步（同电脑版 fr-ui/src/sync.rs、fr-app/src/sync_page.rs）：各页右上角的「已同步」和弹层、「管理此主机 › 同步」页。
// 状态问网页连着的这台（`sync.status`），变一次问一次；写成什么字由核心定（`fr_front::sync`）。
import { signal } from "@preact/signals";
import type { ComponentChildren } from "preact";
import { useEffect, useState } from "preact/hooks";
import { Icon } from "./icons";
import { lang, t, tf } from "./i18n";
import { Cell, CreateButton } from "./lay";
import { Aside, Btn, List, ListRow, Nothing, PrefPage, Section, Words } from "./prefs";
import { openJoin, TwinNote, WaitingKeys } from "./roll";
import { call, can, core, generation, go, link, tick, via } from "./state";
import { attempt, confirm, fail, Popup, Switch } from "./ui";
import { offsetAt } from "./zone";
import "./sync.css";

export type SyncId = "hosts" | "ssh" | "plugins" | "presets" | "notify" | "forges" | "mcp" | "skills" | "memory" | "look";

interface SyncLine {
  machine: string;
  name: string;
  sub: string;
  why: string;
  full: boolean;
  off: boolean;
  check: boolean;
  code: string;
  gone: boolean;
}

interface SyncChange {
  when: string;
  text: string;
  by: string;
}

export interface SyncOdd {
  key: string;
  seen: string;
  name: string;
  text: string;
  act: "wait" | "retry" | "join";
}

interface SyncClass {
  id: SyncId;
  title: string;
  label: string;
  counts: string;
  on: boolean;
  shared: boolean;
  lines: SyncLine[];
  changes: SyncChange[];
  odds: SyncOdd[];
}

interface SyncBoard {
  alone: boolean;
  note: string;
  classes: SyncClass[];
  recent: SyncChange[];
  code: string;
  apart: string;
}

interface Status {
  peers?: { ok_at?: number; error?: string }[];
}

/** 上一次问到的（原样的 JSON），和按哪次连接、哪一版名单、第几次变过的情况问的 */
const status = signal<string | null>(null);
let asked = "";
/** 点「立即同步」的时刻；没点、等够了是 0 */
const poked = signal(0);
/** 点了「立即同步」最多等这么久（毫秒） */
const PATIENCE = 8000;

function refresh(now: boolean): void {
  const board = core();
  const key = `${generation.value}:${board?.store_version() ?? 0}:${board?.sync_turn() ?? 0}`;
  if (!now && asked === key) return;
  asked = key;
  void call("sync.status", now ? { now: true } : {}).then(
    (got) => (status.value = JSON.stringify(got)),
    () => undefined,
  );
}

/** 用到同步情况的页面里叫一次：变了就重问。换了一次连接，旧的不算。 */
export function useSync(): void {
  void tick.value;
  void lang.value;
  const round = generation.value;
  const live = can("sync") && link.value.phase === "live";
  useEffect(() => {
    status.value = null;
    asked = "";
  }, [round]);
  useEffect(() => {
    if (live) refresh(false);
  });
}

/** 上一次问到的 `sync.status`（JSON）；没读到的是 null。用之前叫 [`useSync`]。 */
export const syncStatus = (): string | null => status.value;

/** 我的时区比 UTC 快几分钟 */
const offset = () => offsetAt(Date.now());

/** 一类现在的样子；没读到的是空的。 */
export function syncOf(id: SyncId): SyncClass | null {
  const board = core();
  if (!board || !status.value) return null;
  return JSON.parse(board.synced(id, status.value, Date.now(), offset())) as SyncClass;
}

/** 这台和别的主机同步着这一类。 */
export function syncShared(id: SyncId): boolean {
  return syncOf(id)?.shared ?? false;
}

/** 删 `key`（`plg:名字`、`pre:编号`、`not:编号`、`frg:主机名`、`mcp:编号`、`skl:名称`）的确认框里写的：`body`，别处跟着删的后面再写一句。 */
export function withAlso(key: string, body = ""): string {
  const also = status.value ? (core()?.sync_also_gone(status.value, key) ?? "") : "";
  return [body, also].filter(Boolean).join("\n");
}

/** 开、关一台主机（空的是整类）上 `id` 这一类的同步。 */
function switchSync(id: SyncId, machine: string, on: boolean): void {
  void attempt(() => call("state.apply", { ops: [{ op: "set_sync", class: id, machine, on }] }));
}

async function act(method: string, params: object): Promise<void> {
  await attempt(() => call(method, params));
  refresh(true);
}

/** 照别的主机没换成的：再试一次。 */
export function RetryButton(props: { odd: SyncOdd; disabled?: boolean }) {
  const { key, seen } = props.odd;
  return (
    <Btn disabled={props.disabled} onClick={() => void act("sync.retry", { key, seen: JSON.parse(seen) as unknown })}>
      {t("重试")}
    </Btn>
  );
}

/** 核对设备码：两台上看到的一样才点「一致」。 */
async function checkCode(line: SyncLine): Promise<void> {
  const { name, machine, code } = line;
  if (!code) return fail(t("尚未收到该主机的设备码"));
  const same = await confirm({
    title: tf("核对 {name} 的设备码", { name }),
    body: `${tf("在 {name} 上打开「管理此主机 › 同步」。底部的设备码与下面的一致时，它的更改直接生效。", { name })}\n\n${code}`,
    action: t("一致"),
  });
  if (same) await act("sync.trust", { machine, on: true, code });
}

async function forget(line: SyncLine): Promise<void> {
  const sure = await confirm({
    title: tf("从同步中移除「{name}」？", { name: line.name }),
    body: t("各台主机不再列出它，不影响已同步的内容。"),
    action: t("移除"),
  });
  if (sure) await act("sync.forget", { machine: line.machine });
}

/** 一个点：实心是已同步，空心是没有。 */
function Dot(props: { line: SyncLine }) {
  return <i class={`syd ${props.line.full ? "full" : ""} ${props.line.off ? "off" : ""}`} />;
}

/** 开着的各台，一台一个点。 */
function Dots(props: { lines: SyncLine[] }) {
  return (
    <span class="syds">
      {props.lines
        .filter((line) => !line.off)
        .map((line) => (
          <Dot key={line.machine || line.name} line={line} />
        ))}
    </span>
  );
}

function ClassSwitch(props: { view: SyncClass }) {
  const { id, title, on } = props.view;
  return <Switch small on={on} label={tf("同步{name}", { name: title })} onChange={(next) => switchSync(id, "", next)} />;
}

/** 一台主机：点、名称和一行小字、开关；它改的要核对设备码的多一个按钮，不用了的能去掉。整类关着的单独一台拨不动。 */
function HostLine(props: { view: SyncClass; line: SyncLine }) {
  const { view, line } = props;
  return (
    <div class="syr">
      <Dot line={line} />
      <span class="syn">
        <b>{line.name}</b>
        <small class={line.check ? "warn" : ""} title={line.why || undefined}>
          {line.sub}
        </small>
      </span>
      {line.check && <Btn onClick={() => void checkCode(line)}>{t("核对…")}</Btn>}
      {line.gone && (
        <button class="ib" title={t("从同步中移除…")} onClick={() => void forget(line)}>
          <Icon name="x" />
        </button>
      )}
      <Switch small on={!line.off} label={line.name} disabled={!line.machine || !view.on} onChange={(on) => switchSync(view.id, line.machine, on)} />
    </div>
  );
}

/** 一处更改：时刻、改了什么、在哪台改的。 */
function ChangeLine(props: { change: SyncChange }) {
  const { when, text, by } = props.change;
  return (
    <div class="syc">
      <span class="syw">{when}</span>
      <span class="syt">{text}</span>
      <span class="syb">{by}</span>
    </div>
  );
}

function Log(props: { changes: SyncChange[] }) {
  if (props.changes.length === 0) return null;
  return (
    <div class="sylog">
      <h5>{t("最近的更改")}</h5>
      {props.changes.map((change, index) => (
        <ChangeLine key={index} change={change} />
      ))}
    </div>
  );
}

/** 页头上 `of` 这一类的「已同步」，点开是它的弹层。没有别的主机参与、还没读到的不显示。 */
export function SyncButton(props: { of: SyncId }) {
  useSync();
  const view = syncOf(props.of);
  if (!view?.label) return null;
  // 弹层里写了在哪几台，按钮上自己这台关着的不画点
  const mine = view.lines[0];
  return (
    <Popup
      class="sypop"
      button={(open, toggle) => (
        <button
          class={`sybtn ${open ? "on" : ""}`}
          aria-label={view.label}
          onClick={() => {
            if (!open) refresh(true);
            toggle();
          }}
        >
          {!mine?.off && <Dots lines={view.lines} />}
          {view.label}
        </button>
      )}
    >
      {(close) => (
        <>
          <div class="syhead">
            <span>
              <b>{tf("同步{name}", { name: view.title })}</b>
              <small>{view.counts}</small>
            </span>
            <ClassSwitch view={view} />
          </div>
          {view.on && view.lines.map((line) => <HostLine key={line.machine || line.name} view={view} line={line} />)}
          {view.on && <Log changes={view.changes} />}
          <div class="syfoot">
            <button
              class="btn sm"
              onClick={() => {
                close();
                go("/manage/sync");
              }}
            >
              {view.odds.length === 0 ? t("同步设置") : tf("同步设置 · {n} 项与其他主机不同", { n: view.odds.length })}
            </button>
          </div>
        </>
      )}
    </Popup>
  );
}

// ---------- 「管理此主机 › 同步」 ----------

const ICONS: Record<SyncId, string> = { hosts: "monitor", ssh: "server", plugins: "plug", presets: "rocket", notify: "bell", forges: "pr", mcp: "wrench", skills: "layers", memory: "brain", look: "palette" };

/** 一类：图标、名称和数量、右边只写最要紧的一样、整类的开关；点开看各台、不一样的几条、最近的更改。 */
function ClassRow(props: { view: SyncClass; open: boolean; onToggle: () => void }) {
  const { view, open } = props;
  const state: ComponentChildren = !view.on ? (
    <Cell>{t("已关闭")}</Cell>
  ) : view.lines.some((line) => line.check) ? (
    <Cell tone="warn">{t("待核对设备码")}</Cell>
  ) : view.odds.some((odd) => odd.act === "retry") ? (
    <Cell tone="bad">{t("未能同步")}</Cell>
  ) : (
    <Dots lines={view.lines} />
  );
  return (
    <>
      <ListRow class="sycl" onClick={props.onToggle}>
        <button class="sycv" aria-expanded={open} aria-label={view.title}>
          <Icon name={open ? "down" : "right"} />
        </button>
        <Icon name={ICONS[view.id]} />
        <Words title={view.title} small={view.counts} />
        {state}
        <span onClick={(event) => event.stopPropagation()}>
          <ClassSwitch view={view} />
        </span>
      </ListRow>
      {open && (
        <div class="sybody">
          {view.lines.map((line) => (
            <HostLine key={line.machine || line.name} view={view} line={line} />
          ))}
          {view.odds.map((odd) => (
            <div key={odd.key} class="syr">
              <span class={`syn ${odd.act === "retry" ? "bad" : ""}`}>
                <b>{odd.name}</b>
                <small>{odd.text}</small>
              </span>
              {odd.act === "retry" && <RetryButton odd={odd} />}
              {odd.act === "join" &&
                ([false, true] as const).map((mine) => (
                  <Btn key={String(mine)} onClick={() => void act("sync.join", { key: odd.key, seen: JSON.parse(odd.seen) as unknown, mine })}>
                    {mine ? t("应用到其他主机") : t("使用其他主机的")}
                  </Btn>
                ))}
            </div>
          ))}
          <Log changes={view.changes} />
        </div>
      )}
    </>
  );
}

export function SyncSection() {
  useSync();
  const live = link.value.phase === "live";
  const [open, setOpen] = useState<SyncId | null>(null);
  const host = core();
  const raw = status.value;
  const board = host && raw ? (JSON.parse(host.sync_board(raw, Date.now(), offset())) as SyncBoard) : null;
  const peers = raw ? ((JSON.parse(raw) as Status).peers ?? []) : [];
  const busy = poked.value > 0 && peers.some((peer) => !peer.error && (peer.ok_at ?? 0) < poked.value);
  const poke = () => {
    const at = Date.now();
    poked.value = at;
    refresh(true);
    window.setTimeout(() => poked.value === at && (poked.value = 0), PATIENCE);
  };
  const side = board?.alone ? (
    via ? <CreateButton text={t("添加主机…")} onClick={() => go("/manage/add")} /> : <CreateButton text={t("加入已有主机…")} onClick={openJoin} />
  ) : (
    <Aside disabled={!live || busy} onClick={poke}>
      {busy ? t("正在同步…") : t("立即同步")}
    </Aside>
  );
  const said = !board ? (live ? t("正在读取…") : t("主机未连接")) : board.alone ? t("暂无其他主机。添加后，配置在各台主机之间保持一致。") : "";
  return (
    <PrefPage title={t("同步")} note={board?.note} side={side} back="/manage" wide>
      <TwinNote />
      {!board || said ? (
        <List>
          <Nothing>{said}</Nothing>
        </List>
      ) : (
        <>
          <WaitingKeys />
          <Section>
            <List>
              {board.classes.map((view) => (
                <ClassRow key={view.id} view={view} open={open === view.id} onToggle={() => setOpen(open === view.id ? null : view.id)} />
              ))}
            </List>
          </Section>
          {board.recent.length > 0 && (
            <Section title={t("最近的更改")}>
              <List class="syall">
                {board.recent.map((change, index) => (
                  <ChangeLine key={index} change={change} />
                ))}
              </List>
            </Section>
          )}
          <p class="sytail">
            {board.code && <span>{tf("此主机的设备码：{code}", { code: board.code })}</span>}
            {board.apart}
          </p>
        </>
      )}
    </PrefPage>
  );
}
