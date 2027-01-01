// 设置 → MCP（同电脑版 fr-app/src/mcp_page.rs）：由 Kuai 启动的会话用的 MCP 服务。清单、单个服务、添加三页，
// 添加和编辑、接管各程序自己配的、各种确认的对话框。写什么字、点了是什么都由核心定（`fr_front::mcp`），这里只画、只调接口。
import { signal } from "@preact/signals";
import type { ComponentChildren } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import {
  mcp_add,
  mcp_added,
  mcp_adopting,
  mcp_agree,
  mcp_allow,
  mcp_check,
  mcp_checkable,
  mcp_draft_edit,
  mcp_draft_new,
  mcp_dropping,
  mcp_elsewhere,
  mcp_hosts,
  mcp_login,
  mcp_login_client,
  mcp_one,
  mcp_page,
  mcp_range,
  mcp_redirect,
  mcp_removal,
  mcp_retry,
  mcp_save,
  mcp_save_new,
  mcp_side,
  mcp_steps,
  mcp_takeover,
  mcp_there,
  mcp_took,
  source_service,
} from "./core/fr_web";
import { ByHost, type Desk, type Host, useHosts } from "./byHost";
import { Disconnected, type Conn } from "./conn";
import { lang, t, tf } from "./i18n";
import { Icon, type Mark, ProgramIcon, Tile } from "./icons";
import { Cell, CreateButton, FilterField, FormLine, FormNote, MoreButton, Strip } from "./lay";
import { PCheck } from "./ManagePresets";
import { Aside, Btn, Card, Drop, Free, Line, List, ListRow, Name, Nothing, PrefPage, RefreshButton, Section, Words } from "./prefs";
import { call, can, connection, core, generation, go, link, quietOn, switchHost, tick } from "./state";
import { ItemDialog, ItemNames, type PickOffer } from "./repoPick";
import { Shelf, type ShelfNow, type ShelfRow, type ShelfSection, sources } from "./shelf";
import { useSync, withAlso } from "./sync";
import { autofocus, Cancel, confirm, copyText, Dialog, fail, menu, type MenuEntry, reason, Switch, useChanged } from "./ui";
import { offsetAt } from "./zone";
import "./manageMcp.css";

// 下面几样同核心 `fr_front::mcp` 里的（去掉名字前面的 Mcp）
type Look = "on" | "off" | "own" | "agree" | "absent" | "unsupported";
interface State {
  tone: "plain" | "busy" | "warn" | "bad";
  text: string;
  strip: string;
  act: "none" | "allow" | "fill" | "retry" | "login" | "update";
}
interface Seat {
  id: string;
  name: string;
  logo: string;
  look: Look;
  on: boolean;
  note: string;
  tip: string;
  movable: boolean;
}
interface Row {
  id: string;
  name: string;
  mark: Mark;
  at: string;
  plugin: string;
  /** 各台主机都有的：几台时列「主机」一段 */
  everywhere: boolean;
  asked: boolean;
  range: string;
  state: State;
  seats: Seat[];
  /** 「留在 <哪个文件>」：正文在那里，不能编辑 */
  stay: string;
  /** 别的主机上留在原处的：「仅用于 study」 */
  only: string;
  /** 移走以后又写回去了 */
  back: string;
}
interface Own {
  name: string;
  mark: Mark;
  at: string;
  by: string;
  paths: string;
  tag: string;
  key: string;
  adopt: string;
  twin: string;
  program: string;
  drop: string;
}
interface Page {
  rows: Row[];
  own: Own[];
  adoptable: number;
  tail: string;
  writes: { program: string; name: string; path: string }[];
}
interface Var {
  name: string;
  shown: string;
  secret: boolean;
  missing: boolean;
}
interface One {
  row: Row;
  note: string;
  cmd: boolean;
  transport: string;
  vars: Var[];
  only: string[] | null;
  tools: string[];
  signed: string;
  expired: boolean;
  version: string;
  fresh: boolean;
}
interface Range {
  text: string;
  some: boolean;
  empty: boolean;
  tail: string;
}
interface Entry {
  name: string;
  mark: Mark;
  transport: string;
  at: string;
  vars: Var[];
  ignored: string;
  warn: string;
  has: boolean;
  blank: boolean;
  ask: boolean;
}
interface Add {
  bad: string;
  entries: Entry[];
  query: string;
}
interface Login {
  title: string;
  text: string;
  /** 核心验过的；主机给的不正经时是空的，不给点 */
  url: string;
  paste: string;
  only_paste: boolean;
  client: boolean;
  redirect: string;
}
interface Field {
  name: string;
  value: string;
  prefix: string;
  secret: boolean;
  hint: string;
}
interface Draft {
  id: string;
  title: string;
  name: string;
  cmd: boolean;
  at: string;
  was: string;
  sse: boolean;
  vars: Field[];
  link: string;
  client: string;
  client_secret: string;
}
interface Check {
  notes: { text: string; warn: boolean }[];
  kept: boolean[];
  client_kept: boolean;
  client_note: string;
}
/** 接管里选着的：没交给核心的照默认 */
interface Chosen {
  key: string;
  on: boolean;
  pick: number;
  stay: boolean;
}
interface AdoptGroup {
  key: string;
  name: string;
  mark: Mark;
  on: boolean;
  pick: number;
  note: string;
  choices: { logo: string; by: string; transport: string; at: string; vars: string; paths: string }[];
  ways: { stay: boolean; title: string; note: string }[];
  stay: boolean;
  why: string;
}
interface Adopt {
  title: string;
  groups: AdoptGroup[];
  drops: string[];
  keeps: string[];
  count: number;
  action: string;
}
interface Took {
  name: string;
  program: string;
  text: string;
  bad: boolean;
  backup: string;
  pick: object;
}
interface Ask {
  title: string;
  body: string;
  lines: string[];
  action: string;
}
interface Allow {
  id: string;
  title: string;
  from: string;
  lead: string;
  at: string;
  vars: Var[];
  range: string;
  off: string;
  /** 换成哪一版；不是换新版的空着 */
  renew: string;
  action: string;
}

// ---------- 主机上的 ----------

/** 主机回的那一份（原样的 JSON）；没读到过是空的，读到之前留着上次的 */
const raw = signal("");
/** 没读到的原因 */
const error = signal("");
/** 正在检查哪几个 */
const checking = signal<string[]>([]);
/** 开着的对话框 */
type Open =
  | { kind: "form"; draft: Draft; add: boolean }
  | { kind: "adopt"; only: string; desk: Desk }
  | { kind: "allow"; id: string; renew?: boolean }
  | { kind: "login"; id: string; name: string; turns: Turn[]; begun: Begun }
  | null;
const dialog = signal<Open>(null);

const read = <T,>(text: string) => JSON.parse(text) as T;

function take(board: unknown): void {
  raw.value = JSON.stringify(board);
  error.value = "";
}

export function loadMcp(): Promise<void> {
  if (link.value.phase !== "live" || !can("mcp")) return Promise.resolve();
  return call("mcp.list").then(take, (err) => void (error.value = reason(err)));
}

/** 看着的这台上的 */
const here: Desk = {
  get raw() {
    return raw.value;
  },
  call,
  take,
  load: loadMcp,
  link: connection,
  can,
};

/** 左栏写的：几个、要人处理的（写在点上）。 */
export function mcpSide(): { count: number; need: string } | null {
  void lang.value;
  return raw.value ? read(mcp_side(raw.value)) : null;
}

/** 让主机做一个改动，回的是改完以后的整份；没成的说原因，再读一遍。 */
async function change(method: string, params: object): Promise<boolean> {
  try {
    take(await call(method, params));
    return true;
  } catch (err) {
    fail(reason(err));
    void loadMcp();
    return false;
  }
}

/** 连一次看通不通：等到检查完才回来，其间这几行写「正在检查…」。 */
async function check(ids: string[]): Promise<void> {
  const fresh = ids.filter((id) => !checking.value.includes(id));
  if (fresh.length === 0) return;
  checking.value = [...checking.value, ...fresh];
  await change("mcp.check", { ids: fresh });
  checking.value = checking.value.filter((id) => !fresh.includes(id));
}

const checkable = () => mcp_checkable(raw.value);

// ---------- 各台主机 ----------

/** 别的主机上正在检查哪几个 */
const afar = signal<Record<string, string[]>>({});

const checkingAt = (host: Host) => (host.me ? checking.value : (afar.value[host.id] ?? []));

/** 同 [`check`]，在 `host` 那台上。 */
async function checkAt(host: Host, ids: string[]): Promise<void> {
  if (host.me) return check(ids);
  const { desk, id } = host;
  const fresh = ids.filter((one) => !checkingAt(host).includes(one));
  if (!desk || fresh.length === 0) return;
  afar.value = { ...afar.value, [id]: [...checkingAt(host), ...fresh] };
  try {
    desk.take(await desk.call("mcp.check", { ids: fresh }));
  } catch (err) {
    fail(reason(err));
    void desk.load();
  } finally {
    afar.value = { ...afar.value, [id]: checkingAt(host).filter((one) => !fresh.includes(one)) };
  }
}

/** 连着的各台都检查：`only` 是哪一个，没给的是能检查的全部。 */
function checkAll(hosts: Host[], only?: string): void {
  for (const host of hosts) {
    if (!host.desk?.raw) continue;
    const ids = mcp_checkable(host.desk.raw);
    void checkAt(host, only === undefined ? ids : ids.filter((id) => id === only));
  }
}

/** 各台的清单，交给核心（`McpPlace`）。 */
const placesOf = (hosts: Host[]) => JSON.stringify(hosts.map((host) => ({ name: host.name, board: host.desk?.raw ?? "", checking: checkingAt(host), note: host.note })));

/** 一个服务在各台主机上：「主机」的各行、依次登录第几台、哪几台还没检查过 */
interface Hosts {
  list: HostLine[];
  logins: number[];
  unchecked: boolean[];
}
interface HostLine {
  name: string;
  note: string;
  text: string;
  tone: State["tone"];
  live: boolean;
  act: State["act"];
  signed: boolean;
}
/** 清单的一行要说的别的主机的事 */
interface Else {
  usable: string;
  login: boolean;
}

/** 加好、改好以后回来的那一份：收下，检查新来的（`id` 是改的那个）。 */
function saved(board: unknown, id: string): void {
  const before = raw.value;
  take(board);
  void check(id ? [id] : mcp_added(before, raw.value));
}

// ---------- 点了做什么 ----------

const HOME = "/manage/mcp";
const pageOf = (id: string) => `${HOME}/s/${encodeURIComponent(id)}`;

const asked = (ask: Ask, danger = false) =>
  confirm({ title: ask.title, body: [ask.body, ask.lines.join("\n")].filter(Boolean).join("\n\n"), action: ask.action, danger });

const turn = (id: string, program: string, on: boolean) => change("mcp.switch", { id, program, on });

/** 只认自己配置文件的程序：先问能不能写。 */
async function agree(id: string, seat: Seat): Promise<void> {
  const ask = read<Ask | null>(mcp_agree(raw.value, seat.id, true));
  if (!ask || !(await asked(ask))) return;
  if ((await change("mcp.agree", { program: seat.id, on: true })) && !seat.on) await turn(id, seat.id, true);
}

async function stopWriting(program: string): Promise<void> {
  const ask = read<Ask | null>(mcp_agree(raw.value, program, false));
  if (ask && (await asked(ask, true))) await change("mcp.agree", { program, on: false });
}

/** 问好了再做接管、移除（`mcp.adopt`、`mcp.drop`）；没做成的写原因。 */
async function settle(method: string, found: { view: Ask; ask: object } | null, danger = false, desk = here): Promise<boolean> {
  if (!found || !(await asked(found.view, danger))) return false;
  let done: Took[];
  try {
    const got = await desk.call<{ board: unknown }>(method, found.ask);
    done = read(mcp_took(JSON.stringify(got)));
    desk.take(got.board);
  } catch (err) {
    fail(reason(err));
    void desk.load();
    return false;
  }
  const bad = done.filter((one) => one.bad);
  if (bad.length > 0) fail(bad.map((one) => [one.text, one.backup].filter(Boolean).join("\n")).join("\n"));
  return bad.length === 0;
}

/** 程序自己配着同名的：移到 Kuai，之后照开关来。 */
async function takeover(id: string, program: string): Promise<void> {
  if (!(await settle("mcp.adopt", read(mcp_takeover(raw.value, id, program))))) return;
  const now = seatsOf(id).find((one) => one.id === program);
  if (now?.look === "agree") await agree(id, now);
  else if (now?.look === "off") await turn(id, program, true);
}

/** 从各程序自己的配置里去掉一行。 */
const drop = (own: Own, desk: Desk) => settle("mcp.drop", read(mcp_dropping(desk.raw, own.key)), true, desk);

/** 由 Kuai 接管一行：已有同名的是并过去。 */
function adopt(own: Own, desk: Desk): void {
  if (!own.twin) dialog.value = { kind: "adopt", only: own.key, desk };
  else if (desk === here) void takeover(own.twin, own.program);
  // 并过去以后的开关各台共用，不用再开
  else void settle("mcp.adopt", read(mcp_takeover(desk.raw, own.twin, own.program)), false, desk);
}

function seatsOf(id: string): Seat[] {
  return read<Page>(mcp_page(raw.value, [])).rows.find((row) => row.id === id)?.seats ?? [];
}

/** 点了程序的图标、开关。 */
function flip(id: string, seat: Seat): void {
  if (seat.look === "on" || seat.look === "off") void turn(id, seat.id, seat.look === "off");
  else if (seat.look === "agree") void agree(id, seat);
  else if (seat.look === "own" && seat.movable) void takeover(id, seat.id);
}

async function remove(id: string): Promise<void> {
  const ask = read<Ask | null>(mcp_removal(raw.value, id, withAlso()));
  // 删掉以后那一页自己回到清单
  if (ask && (await asked(ask, true))) await change("mcp.remove", { id });
}

function edit(id: string): void {
  const draft = read<Draft | null>(mcp_draft_edit(raw.value, id));
  if (draft) dialog.value = { kind: "form", draft, add: false };
}

// ---------- 登录 ----------

/** `mcp.login` 回的（核心 `fr_core::mcp::Logging`） */
interface Started {
  login: string;
  needs_client?: boolean;
  paste?: boolean;
}

/** 在本机收回调的：登录着的那台 kuaid 和浏览器在同一台电脑上时由它听，用完 [`hush`]。 */
interface Ear {
  conn: Conn;
  redirect: string;
  wait: string;
}

/** 依次登录的一台；只有一台主机时名称是空的。 */
interface Turn {
  name: string;
  desk: Desk;
}

/** 开始了的一次登录。主机只认发起它的那条连接。 */
interface Begun {
  live: Conn;
  started: Started;
  ear: Ear | null;
}

/** 浏览器和登录着的那台 kuaid 在同一台电脑上：看的是别的主机时，回调也由那台收 */
const NEARBY = ["127.0.0.1", "localhost", "[::1]"].includes(location.hostname);

/** 停下收回调的以后多久端口才空出来 */
const FREED = 300;
/** 刚填的客户端同步到下一台：最多再问几次，一秒一次 */
const SYNCED = 8;

/** 登录的窗口里的一台 */
interface Step {
  name: string;
  text: string;
  done: boolean;
  now: boolean;
}

const sleep = (ms: number) => new Promise((done) => window.setTimeout(done, ms));

async function listen(): Promise<Ear | null> {
  if (!NEARBY) return null;
  let conn: Conn | null = null;
  try {
    const home = await quietOn("");
    conn = home.conn;
    if (!home.hello.capabilities.includes("mcp_login")) throw new Error("unsupported");
    return { conn, ...(await conn.call<{ redirect: string; wait: string }>("mcp.callback")) };
  } catch {
    // 收不了：粘贴网址
    conn?.close();
    return null;
  }
}

/** 不收了，让出端口。 */
function hush(ear: Ear): void {
  const close = () => ear.conn.close();
  void ear.conn.call("mcp.callback.stop", { wait: ear.wait }).then(close, close);
}

/** 问 `desk` 那台去哪登录，要连网。 */
async function begin(id: string, desk: Desk): Promise<Begun> {
  const live = desk.link?.();
  if (!live) throw new Disconnected();
  const ear = await listen();
  try {
    const started = await live.call<Started>("mcp.login", { id, redirect: ear?.redirect ?? mcp_redirect() });
    // 不会跳到这里来的不占着端口
    if (!ear || (!started.paste && !started.needs_client)) return { live, started, ear };
    hush(ear);
    return { live, started, ear: null };
  } catch (err) {
    if (ear) hush(ear);
    throw err;
  }
}

/** 正在问去哪登录、退出登录的是哪个；「主机」里一台一行的，后面跟着哪台（[`signingAt`]） */
const signing = signal("");
const signingAt = (id: string, host: Host) => `${id} ${host.id}`;
/** 离开这一页几次了：问到一半走开的不再弹窗口 */
let left = 0;

/** 「登录…」：要登录的几台依次来，第一台问好了再开窗口。`only` 是只登录这一台。 */
async function login(row: Row, hosts: Host[], only?: Host): Promise<void> {
  if (signing.value) return;
  signing.value = only ? signingAt(row.id, only) : row.id;
  const mine = left;
  const wanted = only ? [only] : row.everywhere && hosts.length > 1 ? read<Hosts>(mcp_hosts(row.id, placesOf(hosts))).logins.map((at) => hosts[at]!) : [];
  const turns = wanted.flatMap(({ name, desk }): Turn[] => (desk?.can?.("mcp_login") ? [{ name, desk }] : []));
  if (turns.length === 0) turns.push({ name: "", desk: here });
  try {
    const begun = await begin(row.id, turns[0]!.desk);
    if (mine === left) dialog.value = { kind: "login", id: row.id, name: row.name, turns, begun };
    else if (begun.ear) hush(begun.ear);
  } catch (err) {
    fail(reason(err));
  } finally {
    signing.value = "";
  }
}

async function logout(id: string, host?: Host): Promise<void> {
  if (signing.value) return;
  signing.value = host ? signingAt(id, host) : id;
  const desk = host?.desk ?? here;
  try {
    desk.take(await desk.call("mcp.logout", { id }));
  } catch (err) {
    fail(reason(err));
    void desk.load();
  }
  signing.value = "";
}

// ---------- 小件 ----------

const tone = (state: State) => (state.tone === "warn" || state.tone === "bad" ? state.tone : undefined);

/** 状态旁边的按钮；`login`：别的主机上要登录。 */
function ActButton(props: { row: Row; off: boolean; hosts: Host[]; login?: boolean }) {
  const { row, off, hosts } = props;
  const click = (run: () => void) => (event: MouseEvent) => {
    event.stopPropagation();
    run();
  };
  switch (row.state.act === "none" && props.login ? "login" : row.state.act) {
    case "allow":
      return (
        <Btn tone="pri" disabled={off} onClick={click(() => (dialog.value = { kind: "allow", id: row.id }))}>
          {t("确认…")}
        </Btn>
      );
    case "fill":
      return (
        <Btn tone="pri" disabled={off} onClick={click(() => edit(row.id))}>
          {t("填写…")}
        </Btn>
      );
    case "retry":
      return (
        <Btn disabled={off} onClick={click(() => void check([row.id]))}>
          {t("重试")}
        </Btn>
      );
    case "login":
      return can("mcp_login") ? (
        <Btn tone="pri" busy={signing.value === row.id} disabled={off || signing.value !== ""} onClick={click(() => void login(row, hosts))}>
          {t("登录…")}
        </Btn>
      ) : null;
    case "update":
      return (
        <Btn disabled={off} onClick={click(() => (dialog.value = { kind: "allow", id: row.id, renew: true }))}>
          {t("更新…")}
        </Btn>
      );
    default:
      return null;
  }
}

/** 点不动的几种：没装、不支持；用着自己的、又移不走的。 */
const stuck = (seat: Seat) => seat.look === "absent" || seat.look === "unsupported" || (seat.look === "own" && !seat.movable);

/** 各家程序的图标，点一下开、关。 */
function Seats(props: { row: Row; off: boolean; still?: boolean }) {
  return (
    <span class="mcp-seats" onClick={(event) => event.stopPropagation()}>
      {props.row.seats.map((seat) => (
        <button
          key={seat.id}
          type="button"
          class={seat.look}
          aria-pressed={seat.look === "on" || seat.look === "own"}
          aria-label={seat.tip}
          title={seat.tip}
          disabled={props.off || props.still || stuck(seat)}
          onClick={() => flip(props.row.id, seat)}
        >
          <ProgramIcon icon={seat.logo} />
        </button>
      ))}
    </span>
  );
}

/** 变量一行一个：名称、写着的值（密钥是圆点）。 */
function Vars(props: { list: Var[] }) {
  return (
    <>
      {props.list.map((one) => (
        <span key={one.name} class={`mcp-var ${one.missing ? "warn" : ""}`}>
          <b>{one.name}</b> {one.shown}
        </span>
      ))}
    </>
  );
}

// ---------- 清单 ----------

/** `host`：别的主机上的，点开到那台上改；`other` 是各台都有的，别的主机上怎样。 */
function ServerRow(props: { row: Row; off: boolean; host?: Host; hosts?: Host[]; other?: Else }) {
  const { row, off, host, hosts, other } = props;
  return (
    <ListRow class="mcp-row" onClick={() => (host ? void switchHost(host.chain, host.name, pageOf(row.id)) : go(pageOf(row.id)))}>
      <Tile mark={row.mark} />
      <Words
        title={
          <>
            {row.name}
            {row.plugin && <i class="plg-chip">{t("插件")}</i>}
            {row.stay && (
              <i class="plg-chip" title={row.stay}>
                {t("留在原处")}
              </i>
            )}
            {row.only && <i class="plg-chip">{row.only}</i>}
            {other?.usable && <i class="plg-chip">{other.usable}</i>}
            {row.range && <i class="plg-chip">{row.range}</i>}
          </>
        }
        small={row.plugin ? row.at : <span class="mono">{row.at}</span>}
      />
      <Cell tone={tone(row.state)} class="mcp-st">
        {row.state.tone === "busy" && <i class="spin sm" />}
        <span title={row.state.strip}>{row.state.text}</span>
      </Cell>
      {row.back && (
        <Cell tone="warn">
          <span title={row.back}>{t("原配置中再次出现")}</span>
        </Cell>
      )}
      {!host && <ActButton row={row} off={off} hosts={hosts ?? []} login={other?.login} />}
      {!row.asked && <Seats row={row} off={off} still={Boolean(host)} />}
    </ListRow>
  );
}

/** 各程序自己配的一行。 */
function OwnRow(props: { own: Own; off: boolean; desk: Desk }) {
  const { own, off, desk } = props;
  const items = (): MenuEntry[] => [{ text: own.drop, danger: true, run: () => void drop(own, desk) }];
  return (
    <ListRow class="mcp-row">
      <Tile mark={own.mark} />
      <Words
        title={
          <>
            {own.name}
            {own.tag && <i class="plg-chip">{own.tag}</i>}
          </>
        }
        small={<span class="mono">{own.at}</span>}
      />
      <Cell class="mcp-st">
        <span title={own.paths}>{own.by}</span>
      </Cell>
      {own.adopt && (
        <Btn disabled={off} onClick={() => adopt(own, desk)}>
          {own.adopt}
        </Btn>
      )}
      {own.drop && <MoreButton disabled={off} items={items} />}
    </ListRow>
  );
}

function ListPage(props: { off: boolean }) {
  const { off } = props;
  const page = raw.value ? read<Page>(mcp_page(raw.value, checking.value)) : null;
  const hosts = useHosts("mcp.list", "mcp", here);
  const many = hosts.length > 1;
  const others = page && many ? read<Record<string, Else>>(mcp_elsewhere(raw.value, placesOf(hosts))) : {};
  const side = (
    <>
      <RefreshButton
        busy={checking.value.length > 0}
        title={t("检查连接")}
        disabled={off || !page || checking.value.length > 0 || checkable().length === 0}
        onClick={() => (many ? checkAll(hosts) : void check(checkable()))}
      />
      <CreateButton text={t("添加…")} disabled={off || !page} onClick={() => go(`${HOME}/add`)} />
    </>
  );
  return (
    <PrefPage title="MCP" note={t("由 Kuai 启动的会话使用以下服务")} side={side} back="/settings" wide class="mcp">
      <Section>
        <List>
          {!page && <Nothing>{error.value || (link.value.phase === "live" ? t("正在读取…") : t("主机未连接"))}</Nothing>}
          {page && error.value && <Nothing>{error.value}</Nothing>}
          {page?.rows.length === 0 && <Nothing>{t("暂无 MCP 服务")}</Nothing>}
          {page?.rows.map((row) => <ServerRow key={row.id} row={row} off={off} hosts={hosts} other={others[row.id]} />)}
        </List>
      </Section>
      {hosts.map((host) => {
        const rows = !host.me && host.desk?.raw ? read<Page>(mcp_there(host.desk.raw, host.name, [])).rows : [];
        return (
          rows.length > 0 && (
            <Section key={host.id}>
              <List>
                {rows.map((row) => (
                  <ServerRow key={row.id} row={row} off={off} host={host} />
                ))}
              </List>
            </Section>
          )
        );
      })}
      <ByHost
        hosts={hosts}
        title={t("各程序自行配置")}
        note={t("照常生效，不受以上开关控制")}
        none={t("此主机上没有自行配置的服务")}
        part={(host) => {
          const desk = host ? host.desk : here;
          if (!desk?.raw) return null;
          const { own, adoptable } = read<Page>(mcp_page(desk.raw, []));
          const side = adoptable > 1 && (
            <Btn disabled={off} onClick={() => (dialog.value = { kind: "adopt", only: "", desk })}>
              {t("全部由 Kuai 管理…")}
            </Btn>
          );
          return { count: own.length, side, rows: own.map((one) => <OwnRow key={one.key} own={one} off={off} desk={desk} />) };
        }}
      />
      {page && <p class="pf-lead">{page.tail}</p>}
      {page && page.writes.length > 0 && (
        <Section title={t("由 Kuai 写入的配置")}>
          <Card>
            {page.writes.map((one) => (
              <Line key={one.program} title={one.name} note={one.path}>
                <Btn disabled={off} onClick={() => void stopWriting(one.program)}>
                  {t("停止写入…")}
                </Btn>
              </Line>
            ))}
          </Card>
        </Section>
      )}
    </PrefPage>
  );
}

// ---------- 单个服务 ----------

/** 使用范围：改了就存。选了「仅所选项目」还一个没勾时先不存。 */
function RangeCard(props: { id: string; only: string[] | null; off: boolean }) {
  const { id, off } = props;
  // 点了、主机还没回的：接着点的照它算。选着「仅所选项目」、还一个没勾的也在这里
  const [now, setNow] = useState<{ only: string[] | null } | null>(null);
  const latest = useRef(now);
  latest.current = now;
  // 换回「所有项目」以前选着的：再换回来照旧
  const [last, setLast] = useState<string[]>([]);
  const [picking, setPicking] = useState(false);
  const only = now ? now.only : props.only;
  const range = read<Range>(mcp_range(raw.value, only ?? undefined));
  const put = async (next: string[] | null) => {
    const mine = { only: next };
    setNow(mine);
    if (next?.length === 0) return;
    await change("mcp.range", next ? { id, only: next } : { id });
    if (latest.current === mine) setNow(null);
  };
  const pick = (some: boolean) => {
    if (some === range.some) return;
    if (some) return void put(last);
    setLast(only ?? []);
    // 一个没勾的没存过，主机上本来就是所有项目
    if (props.only === null && only?.length === 0) setNow(null);
    else void put(null);
  };
  const chosen = only ?? [];
  const offer = range.some ? read<PickOffer>(core()?.pick_projects(raw.value, chosen) ?? '{"tabs":[],"items":[]}') : null;
  const done = () => {
    setPicking(false);
    // 全取消的没有存，照主机上的
    if (chosen.length > 0 || !props.only) return;
    setNow(null);
    fail(t("请至少选择一个项目"));
  };
  return (
    <Section title={t("使用范围")}>
      <Card>
        <Line title={range.empty ? t("仅所选项目") : range.text} note={range.tail}>
          <span class="seg" role="group" aria-label={t("使用范围")}>
            {[false, true].map((some) => (
              <button key={String(some)} class={some === range.some ? "on" : ""} aria-pressed={some === range.some} disabled={off} onClick={() => pick(some)}>
                {some ? t("仅所选项目") : t("所有项目")}
              </button>
            ))}
          </span>
        </Line>
        {offer && (
          <Free>
            <ItemNames
              items={offer.items}
              chosen={chosen}
              empty={t("未选择项目")}
              warn
              disabled={off}
              last={t("请至少选择一个项目")}
              onDrop={(key) => void put(chosen.filter((one) => one !== key))}
            >
              <Btn disabled={off} onClick={() => setPicking(true)}>
                {t("选择项目…")}
              </Btn>
            </ItemNames>
          </Free>
        )}
      </Card>
      {picking && offer && <ItemDialog title={t("选择项目")} offer={offer} chosen={chosen} onChange={(next) => void put(next)} onClose={done} />}
    </Section>
  );
}

/** 「主机」：一台一行，登录、重试、退出登录都在那台上做。 */
function HostLines(props: { row: Row; hosts: Host[]; all: Hosts }) {
  const { row, hosts } = props;
  const { list, logins } = props.all;
  // 几台都要登录的一次点完
  const every = logins.length > 1 && can("mcp_login") && (
    <Btn busy={signing.value === row.id} disabled={signing.value !== ""} onClick={() => void login(row, hosts)}>
      {t("全部登录…")}
    </Btn>
  );
  return (
    <Section title={t("主机")} side={every}>
      <Card>
        {hosts.map((host, at) => {
          const line = list[at]!;
          const able = host.desk?.can?.("mcp_login") ?? false;
          const busy = signing.value === signingAt(row.id, host);
          return (
            <Line key={host.id} title={line.name} note={line.note} off={!line.live}>
              <span class={`mcp-signed ${line.tone}`}>
                {line.tone === "busy" && <i class="spin sm" />}
                {line.text}
              </span>
              {line.act === "login" && able && (
                <Btn busy={busy} disabled={signing.value !== ""} onClick={() => void login(row, hosts, host)}>
                  {t("登录…")}
                </Btn>
              )}
              {line.act === "retry" && <Btn onClick={() => void checkAt(host, [row.id])}>{t("重试")}</Btn>}
              {line.act === "none" && line.signed && able && (
                <Btn busy={busy} disabled={signing.value !== ""} onClick={() => void logout(row.id, host)}>
                  {t("退出登录")}
                </Btn>
              )}
            </Line>
          );
        })}
      </Card>
    </Section>
  );
}

function OnePage(props: { id: string; off: boolean }) {
  const { id, off } = props;
  const now = Date.now();
  const one = raw.value ? read<One | null>(mcp_one(raw.value, id, checking.value, now, offsetAt(now))) : null;
  const mates = useHosts("mcp.list", "mcp", here);
  // 几台主机的：登录、重试在「主机」里，一台一行
  const hosts = one?.row.everywhere && mates.length > 1 ? mates : [];
  const all = hosts.length > 0 ? read<Hosts>(mcp_hosts(id, placesOf(hosts))) : null;
  // 这一页开着：连着、还没检查过的各台检查一次
  const probed = useRef(new Set<string>());
  const fresh = hosts.filter((host, at) => all?.unchecked[at] && !probed.current.has(host.id));
  useEffect(() => {
    for (const host of fresh) {
      probed.current.add(host.id);
      void checkAt(host, [id]);
    }
  }, [fresh.map((host) => host.id).join()]);
  const gone = raw.value !== "" && one === null;
  useEffect(() => {
    if (gone) go(HOME, true);
  }, [gone]);
  if (gone) return null;
  if (!one) {
    return (
      <PrefPage title="MCP" onBack={() => go(HOME)}>
        <List>
          <Nothing>{error.value || (link.value.phase === "live" ? t("正在读取…") : t("主机未连接"))}</Nothing>
        </List>
      </PrefPage>
    );
  }
  const { row } = one;
  const busy = row.state.tone === "busy" || hosts.some((host) => checkingAt(host).includes(id));
  const below = all !== null && (row.state.act === "login" || row.state.act === "retry");
  const side = !row.asked && (
    <>
      <RefreshButton busy={busy} title={t("检查连接")} disabled={off || busy} onClick={() => (all ? checkAll(hosts, id) : void check([id]))} />
      {row.plugin ? (
        <Aside onClick={() => go("/manage/plugins")}>{t("管理插件")}</Aside>
      ) : (
        <button
          class="ib"
          title={t("更多")}
          disabled={off}
          onClick={(event) =>
            menu(event.currentTarget, [...(row.stay ? [] : [{ text: t("编辑…"), run: () => edit(id) }, { sep: true as const }]), { text: t("删除…"), danger: true, run: () => void remove(id) }], { end: true, min: 140 })
          }
        >
          <Icon name="more" />
        </button>
      )}
    </>
  );
  return (
    <PrefPage title={row.name} note={one.note} side={side} onBack={() => go(HOME)} class="mcp">
      {row.state.strip && !below && (
        <div class="mcp-strip">
          <Strip icon={row.asked ? "shieldAlert" : row.state.tone === "bad" ? "circleX" : "triangleAlert"} tone={tone(row.state)}>
            <span>{row.state.strip}</span>
            <ActButton row={row} off={off} hosts={hosts} />
          </Strip>
        </div>
      )}
      {row.back && (
        <div class="mcp-strip">
          <Strip icon="triangleAlert" tone="warn">
            <span>{row.back}</span>
            <Btn disabled={off} onClick={() => void change("mcp.mend", { id, stay: false })}>
              {t("再次移除")}
            </Btn>
            <Btn tone="pri" disabled={off} onClick={() => void change("mcp.mend", { id, stay: true })}>
              {t("改为留在原处")}
            </Btn>
          </Strip>
        </div>
      )}
      <Section title={t("连接|标题")}>
        <Card>
          {row.stay && (
            <Line title={t("配置")} note={t("仅此主机，改动自动生效")}>
              <code class="mcp-at">{row.stay}</code>
            </Line>
          )}
          {row.plugin ? (
            <Line title={t("来源")}>
              <span>{row.at}</span>
            </Line>
          ) : (
            <Line title={one.cmd ? t("命令") : t("网址")} note={one.transport === "SSE" ? "SSE" : undefined}>
              <code class="mcp-at">{row.at}</code>
            </Line>
          )}
          {one.version && (
            <Line title={t("版本")}>
              <span class="mcp-signed">{one.version}</span>
              {one.fresh && (
                <Btn disabled={off} onClick={() => (dialog.value = { kind: "allow", id, renew: true })}>
                  {t("更新…")}
                </Btn>
              )}
            </Line>
          )}
          {one.vars.map((value) => (
            <Line key={value.name} title={<span class="mono">{value.name}</span>}>
              <span class={`mcp-at ${value.missing ? "warn" : ""}`}>{value.shown}</span>
              {value.secret && !row.plugin && !row.asked && !row.stay && (
                <Btn disabled={off} onClick={() => edit(id)}>
                  {value.missing ? t("填写…") : t("更改…")}
                </Btn>
              )}
            </Line>
          ))}
          {one.signed && !all && (
            <Line title={t("登录")}>
              <span class={`mcp-signed ${one.expired ? "warn" : ""}`}>{one.signed}</span>
              {can("mcp_login") && (
                <Btn busy={signing.value === id} disabled={off || signing.value !== ""} onClick={() => void (one.expired ? login(row, []) : logout(id))}>
                  {one.expired ? t("登录…") : t("退出登录")}
                </Btn>
              )}
            </Line>
          )}
        </Card>
      </Section>
      {all && <HostLines row={row} hosts={hosts} all={all} />}
      {!row.asked && (
        <Section title={t("由 Kuai 启动时使用")}>
          <Card>
            {row.seats.map((seat) => (
              <div key={seat.id} class="pf-line mcp-prog">
                <ProgramIcon icon={seat.logo} class={`agi ${seat.look}`} />
                <Name title={seat.name} note={seat.note} />
                <div class="pf-ctl">
                  {seat.look === "own" ? (
                    seat.movable && (
                      <Btn disabled={off} onClick={() => flip(id, seat)}>
                        {t("移到 Kuai…")}
                      </Btn>
                    )
                  ) : (
                    <Switch
                      small
                      label={seat.name}
                      on={seat.look === "agree" ? false : seat.on}
                      disabled={off || stuck(seat)}
                      onChange={() => flip(id, seat)}
                    />
                  )}
                </div>
              </div>
            ))}
          </Card>
        </Section>
      )}
      {!row.asked && <RangeCard key={id} id={id} only={one.only} off={off} />}
      {one.tools.length > 0 && (
        <Section title={t("工具|列表")} count={one.tools.length}>
          <Card>
            <Free class="mcp-tools">
              {one.tools.map((name) => (
                <code key={name}>{name}</code>
              ))}
            </Free>
          </Card>
        </Section>
      )}
    </PrefPage>
  );
}

// ---------- 添加 ----------

/** 添加页的输入框里写着的：开着对话框、加完一条都还在，离开这一页才清掉 */
const typed = signal("");

/** 加粘贴的 `text` 里第 `index` 条；有要填的先开对话框，不然直接加。回没加成的原因。 */
async function add(text: string, index: number, ask: boolean, stay: boolean): Promise<string> {
  if (ask) {
    dialog.value = { kind: "form", draft: read(mcp_draft_new(text, index, "")), add: !stay };
    return "";
  }
  try {
    saved(await call("mcp.save", JSON.parse(mcp_save_new(text, index, "")) as object), "");
  } catch (err) {
    return reason(err);
  }
  return "";
}

function EntryWords(props: { entry: Entry; bad?: string }) {
  const { entry } = props;
  return (
    <span class="mcp-entry">
      <b>
        {entry.name}
        <i class="plg-chip">{entry.transport}</i>
      </b>
      <code>{entry.at}</code>
      <Vars list={entry.vars} />
      {entry.ignored && <small>{entry.ignored}</small>}
      {entry.warn && <small class="warn">{entry.warn}</small>}
      {props.bad && <small class="bad">{props.bad}</small>}
    </span>
  );
}

/** 粘贴的：一条的给「添加」，好几条的能勾，加完没成的留在这里、写着原因。 */
function Pasted(props: { text: string; entries: Entry[]; off: boolean }) {
  const { text, entries } = props;
  const many = entries.length > 1;
  const [skipped, setSkipped] = useState<number[]>([]);
  const [failed, setFailed] = useState<Record<number, string>>({});
  const [busy, setBusy] = useState(false);
  const off = props.off || busy;
  const on = (index: number) => !entries[index].has && !skipped.includes(index);
  const picked = entries.map((_, index) => index).filter(on);
  // 加的时候改了框里的字、离开了：加的还是点的时候那几条，加完不跳走
  const here = useRef(true);
  useEffect(() => () => void (here.current = false), []);
  const run = async (list: number[], stay: boolean) => {
    setBusy(true);
    const ask = !many && entries[list[0]].ask;
    let bad = "";
    for (const index of list) {
      const why = await add(text, index, ask, stay);
      bad ||= why;
      setFailed((all) => ({ ...all, [index]: why }));
    }
    setBusy(false);
    if (bad && !here.current) fail(bad);
    if (!bad && !ask && here.current) go(HOME);
  };
  return (
    <Section
      title={t("将添加")}
      count={many ? entries.length : undefined}
      side={
        many && (
          <Btn tone="pri" busy={busy} disabled={off || picked.length === 0} onClick={() => void run(picked, true)}>
            {tf("添加 {n} 个", { n: picked.length })}
          </Btn>
        )
      }
    >
      <List>
        {entries.map((entry, index) => (
          <ListRow key={index} class="mcp-row tall">
            {many && (
              <PCheck
                label=""
                on={on(index)}
                disabled={off || entry.has}
                onChange={(want) => setSkipped((all) => (want ? all.filter((one) => one !== index) : [...all, index]))}
              />
            )}
            <Tile mark={entry.mark} />
            <EntryWords entry={entry} bad={failed[index]} />
            {entry.has ? (
              <Cell>{t("已添加")}</Cell>
            ) : many ? (
              entry.blank && (
                <Btn disabled={off} onClick={() => void add(text, index, true, true)}>
                  {t("填写…")}
                </Btn>
              )
            ) : (
              <Btn tone="pri" busy={busy} disabled={off} onClick={() => void run([index], false)}>
                {entry.ask ? t("添加…") : t("添加")}
              </Btn>
            )}
          </ListRow>
        ))}
      </List>
    </Section>
  );
}

/** 来源里的一段：公开目录的写全，别的是一块块卡片。 */
function ShelfRows(props: { section: ShelfSection; now: ShelfNow; off: boolean }) {
  const { section, now } = props;
  const registry = read<{ url: string; kind: string }[]>(sources.value || "[]").some((one) => one.url === section.id && one.kind === "registry");
  const pick = (row: ShelfRow) => {
    const draft = read<Draft | null>(source_service(now.got, now.query, row.url, row.index));
    if (draft) dialog.value = { kind: "form", draft, add: true };
  };
  const act = (row: ShelfRow) =>
    row.able ? (
      <Btn disabled={props.off} onClick={() => pick(row)}>
        {row.act}
      </Btn>
    ) : (
      <>
        <Cell>{row.act}</Cell>
        {registry && row.site && (
          <a class="btn h24" href={row.site} target="_blank" rel="noreferrer">
            {t("打开项目网页")}
          </a>
        )}
      </>
    );
  if (!registry) {
    return (
      <div class="mcp-cards">
        {section.rows.map((row) => (
          <div key={row.index} class="mcp-card">
            <Tile mark={row.mark} />
            <span class="ly-words" title={[row.about, row.at].filter(Boolean).join("\n")}>
              <b>{row.name}</b>
              <small>{row.about || row.at}</small>
            </span>
            {act(row)}
          </div>
        ))}
      </div>
    );
  }
  return (
    <List>
      {section.rows.map((row) => (
        <ListRow key={row.index} class="mcp-row tall">
          <Tile mark={row.mark} />
          <span class="mcp-entry">
            <b>{row.name}</b>
            {row.about && <small>{row.about}</small>}
            {row.at && <code>{row.at}</code>}
          </span>
          {act(row)}
        </ListRow>
      ))}
    </List>
  );
}

function AddPage(props: { off: boolean }) {
  const { off } = props;
  useEffect(() => () => void (typed.value = ""), []);
  const view = raw.value ? read<Add>(mcp_add(raw.value, typed.value)) : null;
  const clear = (event: KeyboardEvent) => {
    if (event.key !== "Escape" || !typed.value) return;
    event.stopPropagation();
    typed.value = "";
  };
  const bar = <FilterField search class="mcp-find" box={autofocus} value={typed.value} placeholder={t("搜索，或粘贴网址、命令、JSON 配置")} onInput={(text) => (typed.value = text)} onKeyDown={clear} />;
  const side = can("sources") && <Aside onClick={() => go("/manage/sources")}>{t("来源|列表")}</Aside>;
  return (
    <PrefPage title={t("添加 MCP 服务")} side={side} onBack={() => go(HOME)} bar={bar} wide class="mcp">
      {!view && (
        <List>
          <Nothing>{error.value || (link.value.phase === "live" ? t("正在读取…") : t("主机未连接"))}</Nothing>
        </List>
      )}
      {view?.bad && (
        <Strip icon="circleX" tone="bad">
          <span>{view.bad}</span>
        </Strip>
      )}
      {view && view.entries.length > 0 && <Pasted key={typed.value} text={typed.value} entries={view.entries} off={off} />}
      {view && !view.bad && view.entries.length === 0 && (
        <Shelf mcp text={view.query} have={raw.value}>
          {(section, now) => <ShelfRows section={section} now={now} off={off} />}
        </Shelf>
      )}
    </PrefPage>
  );
}

// ---------- 对话框 ----------

/** 添加、编辑一个。 */
function FormDialog(props: { draft: Draft; add: boolean; onClose: () => void }) {
  const [draft, setDraft] = useState(props.draft);
  const [waiting, setWaiting] = useState(false);
  const [bad, setBad] = useState("");
  // 「登录客户端」多半用不着，收着
  const [client, setClient] = useState(props.draft.client !== "");
  const changed = useChanged(draft);
  const put = (part: Partial<Draft>) => {
    setDraft((old) => ({ ...old, ...part }));
    setBad("");
  };
  const field = (at: number, part: Partial<Field>) => put({ vars: draft.vars.map((one, index) => (index === at ? { ...one, ...part } : one)) });
  const text = JSON.stringify(draft);
  const said = read<Check>(mcp_check(raw.value, text));
  const save = async () => {
    if (waiting) return;
    const built = read<{ ok?: object; error?: string }>(mcp_save(raw.value, text));
    if (!built.ok) return setBad(built.error ?? "");
    setWaiting(true);
    try {
      saved(await call("mcp.save", built.ok), draft.id);
    } catch (err) {
      setBad(reason(err));
      setWaiting(false);
      return;
    }
    props.onClose();
    if (props.add) go(HOME);
  };
  const enter = (event: KeyboardEvent) => event.key === "Enter" && !event.isComposing && void save();
  return (
    <Dialog title={draft.title} onClose={props.onClose} width={560} closable={!waiting} changed={changed} class="mdlg mcp-dlg">
      <div class="mcp-form">
        <FormLine label={t("名称")}>
          <input class="field" ref={autofocus} aria-label={t("名称")} value={draft.name} onInput={(event) => put({ name: event.currentTarget.value })} onKeyDown={enter} />
        </FormLine>
        <FormLine label={draft.cmd ? t("命令") : t("网址")} aside={draft.cmd && <FormNote>{t("将在使用它的每台主机上运行")}</FormNote>}>
          <input
            class="field mono"
            spellcheck={false}
            aria-label={draft.cmd ? t("命令") : t("网址")}
            placeholder={draft.cmd ? t("例如 npx -y some-mcp") : t("例如 https://mcp.example.com/mcp")}
            value={draft.at}
            onInput={(event) => put({ at: event.currentTarget.value })}
            onKeyDown={enter}
          />
        </FormLine>
        <FormLine label={draft.cmd ? t("环境变量") : t("请求头")}>
          {draft.vars.map((one, at) => (
            <span key={at} class="mcp-kv">
              <input
                class="field mono"
                spellcheck={false}
                aria-label={t("名称")}
                placeholder={draft.cmd ? t("例如 API_KEY") : t("例如 Authorization")}
                value={one.name}
                onInput={(event) => field(at, { name: event.currentTarget.value })}
              />
              <span class="field mcp-val">
                {one.prefix && <i>{one.prefix}</i>}
                <input
                  // 类型定义按 type 分了几种，写成变量就对不上：都当文本框的属性
                  type={(one.secret ? "password" : "text") as "text"}
                  autocomplete="off"
                  spellcheck={false}
                  aria-label={t("值")}
                  placeholder={said.kept[at] ? t("已填，留空则不修改") : t("值")}
                  value={one.value}
                  onInput={(event) => field(at, { value: event.currentTarget.value })}
                  onKeyDown={enter}
                />
              </span>
              <button type="button" class={`ib ${one.secret ? "on" : ""}`} aria-pressed={one.secret} title={t("作为密钥保管")} onClick={() => field(at, { secret: !one.secret })}>
                <Icon name="lock" />
              </button>
              <button type="button" class="ib" title={t("移除")} onClick={() => put({ vars: draft.vars.filter((_, index) => index !== at) })}>
                <Icon name="x" />
              </button>
              {one.hint && <p class="ly-fnote">{one.hint}</p>}
            </span>
          ))}
          <span class="mcp-more">
            <Btn ghost icon="plus" onClick={() => put({ vars: [...draft.vars, { name: "", value: "", prefix: "", secret: true, hint: "" }] })}>
              {t("添加")}
            </Btn>
            {draft.link && (
              <a class="btn h24 ghost" href={draft.link} target="_blank" rel="noreferrer">
                {t("获取密钥")}
              </a>
            )}
          </span>
          {said.notes.map((note) => (
            <p key={note.text} class={`ly-fnote ${note.warn ? "warn" : ""}`}>
              {note.text}
            </p>
          ))}
        </FormLine>
        {!draft.cmd && (
          <FormLine label={t("登录客户端")} aside={client && <FormNote>{said.client_note}</FormNote>}>
            {client ? (
              <>
                <input
                  class="field mono"
                  spellcheck={false}
                  ref={props.draft.client ? undefined : autofocus}
                  aria-label={t("客户端 ID")}
                  placeholder={t("客户端 ID")}
                  value={draft.client}
                  onInput={(event) => put({ client: event.currentTarget.value })}
                  onKeyDown={enter}
                />
                <input
                  class="field mono"
                  type="password"
                  autocomplete="off"
                  aria-label={t("客户端密钥（可选）")}
                  placeholder={said.client_kept ? t("已填，留空则不修改") : t("客户端密钥（可选）")}
                  value={draft.client_secret}
                  onInput={(event) => put({ client_secret: event.currentTarget.value })}
                  onKeyDown={enter}
                />
              </>
            ) : (
              <span class="mcp-more">
                <Btn ghost onClick={() => setClient(true)}>
                  {t("填写…")}
                </Btn>
              </span>
            )}
          </FormLine>
        )}
        {bad && <p class="dbad">{bad}</p>}
      </div>
      <div class="dbtns">
        <Cancel disabled={waiting} />
        <button class="btn pri" disabled={waiting} onClick={() => void save()}>
          {draft.id ? t("保存") : t("添加")}
        </button>
      </div>
    </Dialog>
  );
}

/**
 * 登录：写明要去的网站，人点了才开浏览器；跳回来的那一下由本机收，没收到的粘贴网址。服务只认事先登记的客户端时，先填客户端，
 * 存好接着登录。主机只认发起的那条连接，没成的那一次也不能再用：断开、没登录成以后给「重新开始」。
 *
 * 登录信息只存在各台主机上：几台都要登录的依次来（`turns`），一台成了接着问下一台，浏览器由人再点一下（自己开的会被拦下）。
 */
function LoginDialog(props: { id: string; name: string; turns: Turn[]; begun: Begun; onClose: () => void }) {
  const { turns } = props;
  const [at, setAt] = useState(0);
  const { desk } = turns[at]!;
  const [now, setNow] = useState(props.begun);
  const [opened, setOpened] = useState(false);
  const [waiting, setWaiting] = useState(false);
  // 这一次不能用了，要重新开始
  const [over, setOver] = useState(false);
  const [bad, setBad] = useState("");
  const [back, setBack] = useState("");
  const [client, setClient] = useState("");
  const [secret, setSecret] = useState("");
  const busy = useRef(false);
  const gone = useRef(false);
  const view = read<Login>(mcp_login(props.name, JSON.stringify(now.started), now.ear !== null));

  /** 做一件要等的事；没成的写原因，返回假。 */
  const run = async (work: () => Promise<void>): Promise<boolean> => {
    busy.current = true;
    setWaiting(true);
    setBad("");
    try {
      await work();
      return true;
    } catch (err) {
      setBad(reason(err));
      return false;
    } finally {
      busy.current = false;
      setWaiting(false);
    }
  };
  /** 浏览器跳回来的、粘贴的网址交给主机。没成的还能再粘贴一次：粘错了的主机还等着。 */
  const finish = async (url: string) => {
    if (busy.current) return;
    const done = await run(async () => {
      desk.take(await now.live.call("mcp.login.finish", { login: now.started.login, url }));
      if (at + 1 === turns.length) props.onClose();
    });
    if (gone.current) return;
    if (!done) return setOver(true);
    if (at + 1 === turns.length) return;
    setAt(at + 1);
    setOpened(false);
    await again(turns[at + 1]!.desk, SYNCED);
  };
  /** 重新问一次去哪登录。`wait`：刚在上一台填的客户端还没同步到这一台的，最多再问几次 */
  const again = async (to = desk, wait = 0) => {
    if (busy.current) return;
    const done = await run(async () => {
      if (now.ear) {
        setNow({ ...now, ear: null });
        await sleep(FREED);
      }
      let next = await begin(props.id, to);
      for (let left = wait; left > 0 && next.started.needs_client && client && !gone.current; left--) {
        await sleep(1000);
        next = await begin(props.id, to);
      }
      if (gone.current) return void (next.ear && hush(next.ear));
      setNow(next);
      setOpened(false);
      setOver(false);
      setBack("");
    });
    if (!done) setOver(true);
  };
  const save = async () => {
    if (busy.current || !client.trim()) return;
    const ask = read<object | null>(mcp_login_client(desk.raw, props.id, client, secret));
    if (!ask) return setBad(t("此服务由插件提供，无法填写客户端"));
    if (await run(async () => desk.take(await desk.call("mcp.save", ask)))) await again();
  };

  useEffect(() => () => void (gone.current = true), []);
  useEffect(() => {
    const { ear } = now;
    if (!ear) return;
    let mine = true;
    ear.conn.call<{ url: string }>("mcp.callback.wait", { wait: ear.wait }).then(
      ({ url }) => {
        if (!mine) return;
        if (url) return void finish(url);
        setOver(true);
        setBad(t("登录已超时，请重新开始"));
      },
      // 收回调的那条断了：只能粘贴
      () => mine && setNow({ ...now, ear: null }),
    );
    return () => {
      mine = false;
      hush(ear);
    };
  }, [now]);
  // 断开了、换了一条连接：主机不再认这一次
  void generation.value;
  const lost = link.value.phase !== "live" || desk.link?.() !== now.live;
  useEffect(() => {
    if (!lost || busy.current || view.client) return;
    if (now.ear) setNow({ ...now, ear: null });
    setOver(true);
    setBad(t("主机未连接"));
  }, [lost]);

  const { text, list: steps } = read<{ text: string; list: Step[] }>(mcp_steps(view.text, turns.map((turn) => turn.name), at, opened && !over));
  const paste = () => back.trim() && void finish(back.trim());
  return (
    <Dialog title={view.title} onClose={props.onClose} width={480} closable={!waiting} pinned changed={view.client && (client !== "" || secret !== "")} class="mdlg mcp-dlg">
      <div class="mcp-login">
        <p class="dbody">{text}</p>
        {steps.length > 0 && (
          <div class="mcp-steps">
            {steps.map((step) => (
              <div key={step.name} class={step.now ? "now" : ""}>
                <i>{step.done ? <Icon name="check" /> : step.now && opened && !over ? <b class="spin sm" /> : null}</i>
                <span>{step.name}</span>
                <small>{step.text}</small>
              </div>
            ))}
          </div>
        )}
        {view.client ? (
          <>
            <div class="mcp-lab">
              <span>{t("回调地址")}</span>
              <span class="mcp-addr">
                <code>{view.redirect}</code>
                <button type="button" class="ib" title={t("复制")} onClick={() => void copyText(view.redirect)}>
                  <Icon name="copy" />
                </button>
              </span>
            </div>
            <label>
              <span>{t("客户端 ID")}</span>
              <input class="field mono" spellcheck={false} ref={autofocus} value={client} onInput={(event) => setClient(event.currentTarget.value)} onKeyDown={(event) => event.key === "Enter" && void save()} />
            </label>
            <label>
              <span>{t("客户端密钥（可选）")}</span>
              <input class="field mono" type="password" autocomplete="off" value={secret} onInput={(event) => setSecret(event.currentTarget.value)} onKeyDown={(event) => event.key === "Enter" && void save()} />
            </label>
          </>
        ) : (
          <>
            {steps.length === 0 && opened && now.ear && !over && (
              <p class="mcp-said bare">
                <i class="spin sm" />
                {t("等待登录…")}
              </p>
            )}
            <label>
              <span>{view.paste}</span>
              <span class="mcp-back">
                <input
                  class="field mono"
                  spellcheck={false}
                  autocomplete="off"
                  ref={view.only_paste ? autofocus : undefined}
                  placeholder="http://127.0.0.1:…"
                  value={back}
                  onInput={(event) => setBack(event.currentTarget.value)}
                  onKeyDown={(event) => event.key === "Enter" && !event.isComposing && paste()}
                />
                <button type="button" class="btn" disabled={waiting || !back.trim()} onClick={paste}>
                  {t("继续")}
                </button>
              </span>
            </label>
          </>
        )}
        {bad && <p class="dbad">{bad}</p>}
      </div>
      <div class="dbtns">
        <Cancel disabled={waiting} />
        {view.client ? (
          <button class="btn pri" disabled={waiting || !client.trim()} onClick={() => void save()}>
            {waiting && <i class="spin sm" />}
            {t("继续")}
          </button>
        ) : over || waiting || !view.url ? (
          <button class="btn pri" disabled={waiting || !over} onClick={() => void again()}>
            {waiting && <i class="spin sm" />}
            {over ? t("重新开始") : t("在浏览器中打开")}
          </button>
        ) : (
          // 链接：点了就开，不会被当成弹出窗口拦下
          <a class="btn pri" href={view.url} target="_blank" rel="noreferrer" onClick={() => setOpened(true)}>
            {t("在浏览器中打开")}
          </a>
        )}
      </div>
    </Dialog>
  );
}

/** 逐条的结果，没成的能单独重试。 */
function Results(props: { list: Took[]; busy: boolean; onRetry: (at: number) => void }) {
  return (
    <div class="mcp-took">
      {props.list.map((one, at) => (
        <div key={at} class={one.bad ? "bad" : ""}>
          <Icon name={one.bad ? "circleX" : "check"} />
          <span>
            <b>
              {one.name}
              <i>{one.program}</i>
            </b>
            <small>{one.text}</small>
            {one.backup && <small>{one.backup}</small>}
          </span>
          {one.bad && (
            <Btn disabled={props.busy} onClick={() => props.onRetry(at)}>
              {t("重试")}
            </Btn>
          )}
        </div>
      ))}
    </div>
  );
}

/** 由 Kuai 接管：逐个选内容、留在原处还是移过来。`only` 是只接管这一行，空着是全部。有没做成的才列结果。 */
function AdoptDialog(props: { only: string; desk: Desk; onClose: () => void }) {
  const { only, desk } = props;
  const [chosen, setChosen] = useState<Chosen[]>([]);
  const [waiting, setWaiting] = useState(false);
  const [bad, setBad] = useState("");
  const [done, setDone] = useState<Took[] | null>(null);
  /** 交给主机，回来的逐条写成字；没成的返回 null */
  const send = async (ask: object): Promise<Took[] | null> => {
    setWaiting(true);
    setBad("");
    try {
      const got = await desk.call<{ board: unknown }>("mcp.adopt", ask);
      if (desk === here) saved(got.board, "");
      else desk.take(got.board);
      return read<Took[]>(mcp_took(JSON.stringify(got)));
    } catch (err) {
      setBad(reason(err));
      return null;
    } finally {
      setWaiting(false);
    }
  };
  if (done) {
    const retry = async (at: number) => {
      const got = await send(read(mcp_retry(JSON.stringify(done[at].pick))));
      if (got?.[0]) setDone(done.map((one, index) => (index === at ? got[0] : one)));
    };
    return (
      <Dialog title={t("接管结果")} onClose={props.onClose} width={560} closable={!waiting} class="mdlg mcp-dlg">
        <Results list={done} busy={waiting} onRetry={(at) => void retry(at)} />
        {bad && <p class="dbad">{bad}</p>}
        <div class="dbtns">
          <button class="btn pri" disabled={waiting} onClick={props.onClose}>
            {t("完成")}
          </button>
        </div>
      </Dialog>
    );
  }
  const { view, ask } = read<{ view: Adopt; ask: object }>(mcp_adopting(desk.raw, only, JSON.stringify(chosen)));
  const set = (group: AdoptGroup, part: Partial<Chosen>) =>
    setChosen((all) => [...all.filter((one) => one.key !== group.key), { key: group.key, on: group.on, pick: group.pick, stay: group.stay, ...part }]);
  const run = async () => {
    const list = await send(ask);
    if (!list) return;
    if (list.some((one) => one.bad)) setDone(list);
    else props.onClose();
  };
  const one = only !== "";
  return (
    <Dialog title={view.title} onClose={props.onClose} width={560} closable={!waiting} changed={chosen.length > 0} class="mdlg mcp-dlg">
      <div class="mcp-imp">
        {view.groups.map((group) => (
          <div key={group.key} class={one ? "one" : ""}>
            {one ? (
              group.choices.length > 1 && <p class="mcp-why">{group.note}</p>
            ) : (
              <div class="mcp-gh">
                <PCheck label={group.name} on={group.on} disabled={waiting} onChange={(on) => set(group, { on })} />
                <small title={group.note}>{group.note}</small>
                <Drop
                  label={group.name}
                  text={group.ways.find((way) => way.stay === group.stay)?.title}
                  disabled={waiting || !group.on}
                  min={300}
                  items={() => group.ways.map((way) => ({ text: way.title, desc: way.note, on: way.stay === group.stay, run: () => set(group, { stay: way.stay }) }))}
                />
              </div>
            )}
            {group.choices.length === 1 ? (
              <ChoiceBody choice={group.choices[0]} />
            ) : (
              <div class="mcp-two">
                {group.choices.map((choice, at) => (
                  <button key={at} type="button" class={at === group.pick ? "on" : ""} aria-pressed={at === group.pick} disabled={waiting || !group.on} onClick={() => set(group, { pick: at })}>
                    <span>
                      <ProgramIcon icon={choice.logo} />
                      {choice.by}
                    </span>
                    <ChoiceBody choice={choice} />
                  </button>
                ))}
              </div>
            )}
            {one && (
              <div class="dopts" role="radiogroup">
                {group.ways.map((way) => (
                  <button key={way.title} type="button" role="radio" aria-checked={way.stay === group.stay} class={`dopt ${way.stay === group.stay ? "on" : ""}`} disabled={waiting} onClick={() => set(group, { stay: way.stay })}>
                    <i class="radio" />
                    <span>
                      <b>{way.title}</b>
                      <small>{way.note}</small>
                    </span>
                  </button>
                ))}
              </div>
            )}
            {group.why && group.on && <p class="mcp-why">{group.why}</p>}
          </div>
        ))}
        {(view.drops.length > 0 || view.keeps.length > 0) && (
          <div class="mcp-drops">
            {[...view.drops, ...view.keeps].map((line, at) => (
              <span key={at}>{line}</span>
            ))}
          </div>
        )}
      </div>
      {bad && <p class="dbad">{bad}</p>}
      <div class="dbtns">
        <Cancel disabled={waiting} />
        <button class="btn pri" disabled={waiting || view.count === 0} onClick={() => void run()}>
          {waiting && <i class="spin" />}
          {view.action}
        </button>
      </div>
    </Dialog>
  );
}

function ChoiceBody(props: { choice: AdoptGroup["choices"][number] }) {
  const { choice } = props;
  return (
    <span class="mcp-cb" title={choice.paths}>
      <code>{choice.at}</code>
      {choice.vars && <small>{choice.vars}</small>}
    </span>
  );
}

/** 确认 AI 加的、改的：写出全部内容，「移除」「允许」。 */
/** 允许 AI 加的；`renew`：换成目录里的新版。 */
function AllowDialog(props: { id: string; renew: boolean; onClose: () => void }) {
  const [waiting, setWaiting] = useState(false);
  // 看到的是打开时的那一版：之后又变了的，主机不认，重新来过
  const [found] = useState(() => read<{ view: Allow; method: string; ask: object } | null>(mcp_allow(raw.value, props.id, props.renew)));
  useEffect(() => {
    if (!found) props.onClose();
  }, []);
  if (!found) return null;
  const { view, method, ask } = found;
  // 新版多出来的变量接着填
  const next = () => (view.renew && view.vars.length > 0 ? edit(view.id) : void check([view.id]));
  const run = async (method: string, params: object, then?: () => void) => {
    setWaiting(true);
    const ok = await change(method, params);
    props.onClose();
    if (ok) then?.();
  };
  const rows: [string, ComponentChildren][] = [
    [t("使用范围"), view.range],
    [t("不使用的程序"), view.off],
  ];
  return (
    <Dialog title={view.title} onClose={props.onClose} width={520} closable={!waiting} class="mdlg mcp-dlg">
      <p class="dbody">{view.from}</p>
      <div class="mcp-what">
        <small>{view.lead}</small>
        <code>{view.at}</code>
        <Vars list={view.vars} />
      </div>
      <dl class="mcp-facts">
        {rows.map(
          ([name, value]) =>
            value && (
              <div key={name}>
                <dt>{name}</dt>
                <dd>{value}</dd>
              </div>
            ),
        )}
      </dl>
      <div class="dbtns">
        {!view.renew && (
          <button class="btn ghost dgr mcp-left" disabled={waiting} onClick={() => void run("mcp.remove", { id: view.id })}>
            {t("移除")}
          </button>
        )}
        <Cancel disabled={waiting} />
        <button class="btn pri" disabled={waiting} onClick={() => void run(method, ask, next)}>
          {view.action}
        </button>
      </div>
    </Dialog>
  );
}

function Dialogs() {
  const now = dialog.value;
  const close = () => (dialog.value = null);
  switch (now?.kind) {
    case "form":
      return <FormDialog draft={now.draft} add={now.add} onClose={close} />;
    case "adopt":
      return <AdoptDialog only={now.only} desk={now.desk} onClose={close} />;
    case "allow":
      return <AllowDialog id={now.id} renew={now.renew === true} onClose={close} />;
    case "login":
      return <LoginDialog id={now.id} name={now.name} turns={now.turns} begun={now.begun} onClose={close} />;
    default:
      return null;
  }
}

export function McpSection(props: { add: boolean; server?: string }) {
  // 删除时写别的主机跟不跟着删
  useSync();
  void lang.value;
  void tick.value;
  const live = link.value.phase === "live";
  // 回到这一页、重连上、同步过来新的：再读一遍（命令行、会话里可能加过）
  const turn = core()?.sync_turn() ?? 0;
  useEffect(() => {
    void loadMcp();
  }, [live, generation.value, turn]);
  // 旧版主机没有这一页（换过来的、收藏的网址）
  const none = live && !can("mcp");
  useEffect(() => {
    if (none) go("/settings", true);
  }, [none]);
  useEffect(
    () => () => {
      left++;
      dialog.value = null;
    },
    [],
  );
  return (
    <>
      {props.add ? <AddPage off={!live} /> : props.server ? <OnePage key={props.server} id={props.server} off={!live} /> : <ListPage off={!live} />}
      {raw.value && <Dialogs />}
    </>
  );
}
