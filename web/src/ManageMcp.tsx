// 管理此主机 → MCP（同电脑版 fr-app/src/mcp_page.rs）：由 Kuai 启动的会话用的 MCP 服务。清单、单个服务、添加三页，
// 添加和编辑、导入、各种确认的对话框。写什么字、点了是什么都由核心定（`fr_front::mcp`），这里只画、只调接口。
import { signal } from "@preact/signals";
import type { ComponentChildren } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import {
  mcp_add,
  mcp_added,
  mcp_agree,
  mcp_allow,
  mcp_check,
  mcp_checkable,
  mcp_draft_edit,
  mcp_draft_new,
  mcp_import,
  mcp_login,
  mcp_login_client,
  mcp_market,
  mcp_market_draft,
  mcp_one,
  mcp_page,
  mcp_range,
  mcp_redirect,
  mcp_removal,
  mcp_retry,
  mcp_save,
  mcp_save_new,
  mcp_side,
  mcp_sync_key,
  mcp_takeover,
  mcp_took,
} from "./core/fr_web";
import { Disconnected, type Conn } from "./conn";
import { lang, t, tf } from "./i18n";
import { Icon, Logo, type Mark } from "./icons";
import { Cell, CreateButton, FilterField, FormLine, FormNote, Strip } from "./lay";
import { PCheck } from "./ManagePresets";
import { Aside, Btn, Card, Free, Line, List, ListRow, Name, Nothing, PrefPage, RefreshButton, Section, Words } from "./prefs";
import { call, can, connection, core, generation, go, link, quietOn, tick } from "./state";
import { SyncButton, useSync, withAlso } from "./sync";
import { autofocus, Cancel, confirm, copyText, Dialog, fail, menu, reason, Switch, useChanged } from "./ui";
import { offsetAt } from "./zone";
import "./manageMcp.css";

// 下面几样同核心 `fr_front::mcp` 里的（去掉名字前面的 Mcp）
type Look = "on" | "off" | "own" | "agree" | "absent" | "unsupported";
interface State {
  tone: "plain" | "busy" | "warn" | "bad";
  text: string;
  strip: string;
  act: "none" | "allow" | "fill" | "retry" | "login";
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
  asked: boolean;
  range: string;
  state: State;
  seats: Seat[];
}
interface Page {
  rows: Row[];
  own: { name: string; mark: string; at: string; by: string; paths: string; tag: string }[];
  importable: number;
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
}
interface Range {
  text: string;
  some: boolean;
  empty: boolean;
  projects: { key: string; name: string; place: string; on: boolean; last: boolean }[];
  many: boolean;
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
  common: { name: string; mark: string; about: string; need: string; has: boolean; ask: boolean }[];
  none: string;
  query: string;
}
interface Listed {
  name: string;
  mark: Mark;
  publisher: string;
  about: string;
  at: string;
  site: string;
  able: boolean;
  has: boolean;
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
interface Import {
  groups: {
    key: string;
    name: string;
    mark: Mark;
    on: boolean;
    pick: number;
    note: string;
    choices: { logo: string; by: string; transport: string; at: string; vars: string; paths: string }[];
  }[];
  drops: string[];
  keeps: string[];
  count: number;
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
  | { kind: "import" }
  | { kind: "allow"; id: string }
  | { kind: "login"; id: string; name: string; begun: Begun }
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

/** 程序自己配着同名的：移到 Kuai，之后照开关来。 */
async function takeover(id: string, seat: Seat): Promise<void> {
  const found = read<{ view: Ask; ask: object } | null>(mcp_takeover(raw.value, id, seat.id));
  if (!found || !(await asked(found.view))) return;
  let done: Took[];
  try {
    const got = await call<{ board: unknown }>("mcp.import", found.ask);
    done = read(mcp_took(JSON.stringify(got), true));
    take(got.board);
  } catch (err) {
    fail(reason(err));
    return;
  }
  const bad = done.filter((one) => one.bad);
  if (bad.length > 0) return fail(bad.map((one) => [one.text, one.backup].filter(Boolean).join("\n")).join("\n"));
  const now = seatsOf(id).find((one) => one.id === seat.id);
  if (now?.look === "agree") await agree(id, now);
  else if (now?.look === "off") await turn(id, seat.id, true);
}

function seatsOf(id: string): Seat[] {
  return read<Page>(mcp_page(raw.value, [])).rows.find((row) => row.id === id)?.seats ?? [];
}

/** 点了程序的图标、开关。 */
function flip(id: string, seat: Seat): void {
  if (seat.look === "on" || seat.look === "off") void turn(id, seat.id, seat.look === "off");
  else if (seat.look === "agree") void agree(id, seat);
  else if (seat.look === "own" && seat.movable) void takeover(id, seat);
}

async function remove(id: string): Promise<void> {
  const ask = read<Ask | null>(mcp_removal(raw.value, id, withAlso(mcp_sync_key(id))));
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

/** 问主机去哪登录，要连网。 */
async function begin(id: string): Promise<Begun> {
  const live = connection();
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

/** 正在问去哪登录、退出登录的是哪个 */
const signing = signal("");
/** 离开这一页几次了：问到一半走开的不再弹窗口 */
let left = 0;

/** 「登录…」：问好了再开窗口。 */
async function login(row: Row): Promise<void> {
  if (signing.value) return;
  signing.value = row.id;
  const mine = left;
  try {
    const begun = await begin(row.id);
    if (mine === left) dialog.value = { kind: "login", id: row.id, name: row.name, begun };
    else if (begun.ear) hush(begun.ear);
  } catch (err) {
    fail(reason(err));
  } finally {
    signing.value = "";
  }
}

async function logout(id: string): Promise<void> {
  if (signing.value) return;
  signing.value = id;
  await change("mcp.logout", { id });
  signing.value = "";
}

// ---------- 小件 ----------

const Tile = (props: { mark: Mark }) => (
  <span class="mcp-tile" aria-hidden="true">
    {props.mark.letter}
  </span>
);

const tone = (state: State) => (state.tone === "warn" || state.tone === "bad" ? state.tone : undefined);

/** 状态旁边的按钮。 */
function ActButton(props: { row: Row; off: boolean }) {
  const { row, off } = props;
  const click = (run: () => void) => (event: MouseEvent) => {
    event.stopPropagation();
    run();
  };
  switch (row.state.act) {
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
        <Btn tone="pri" busy={signing.value === row.id} disabled={off || signing.value !== ""} onClick={click(() => void login(row))}>
          {t("登录…")}
        </Btn>
      ) : null;
    default:
      return null;
  }
}

/** 点不动的几种：没装、不支持；用着自己的、又移不走的。 */
const stuck = (seat: Seat) => seat.look === "absent" || seat.look === "unsupported" || (seat.look === "own" && !seat.movable);

/** 各家程序的图标，点一下开、关。 */
function Seats(props: { row: Row; off: boolean }) {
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
          disabled={props.off || stuck(seat)}
          onClick={() => flip(props.row.id, seat)}
        >
          <Logo name={seat.logo} />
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

function ServerRow(props: { row: Row; off: boolean }) {
  const { row, off } = props;
  return (
    <ListRow class="mcp-row" onClick={() => go(pageOf(row.id))}>
      <Tile mark={row.mark} />
      <Words
        title={
          <>
            {row.name}
            {row.plugin && <i class="plg-chip">{t("插件")}</i>}
            {row.range && <i class="plg-chip">{row.range}</i>}
          </>
        }
        small={row.plugin ? row.at : <span class="mono">{row.at}</span>}
      />
      <Cell tone={tone(row.state)} class="mcp-st">
        {row.state.tone === "busy" && <i class="spin sm" />}
        <span title={row.state.strip}>{row.state.text}</span>
      </Cell>
      <ActButton row={row} off={off} />
      {!row.asked && <Seats row={row} off={off} />}
    </ListRow>
  );
}

function ListPage(props: { off: boolean }) {
  const { off } = props;
  const page = raw.value ? read<Page>(mcp_page(raw.value, checking.value)) : null;
  const side = (
    <>
      <SyncButton of="mcp" />
      <RefreshButton busy={checking.value.length > 0} title={t("检查连接")} disabled={off || !page || checking.value.length > 0 || checkable().length === 0} onClick={() => void check(checkable())} />
      <CreateButton text={t("添加…")} disabled={off || !page} onClick={() => go(`${HOME}/add`)} />
    </>
  );
  return (
    <PrefPage title="MCP" note={t("由 Kuai 启动的会话使用以下服务")} side={side} back="/manage" wide class="mcp">
      <Section>
        <List>
          {!page && <Nothing>{error.value || (link.value.phase === "live" ? t("正在读取…") : t("主机未连接"))}</Nothing>}
          {page && error.value && <Nothing>{error.value}</Nothing>}
          {page?.rows.length === 0 && <Nothing>{t("暂无 MCP 服务")}</Nothing>}
          {page?.rows.map((row) => <ServerRow key={row.id} row={row} off={off} />)}
        </List>
      </Section>
      {page && page.own.length > 0 && (
        <Section
          title={t("各程序自行配置")}
          count={page.own.length}
          side={
            page.importable > 0 && (
              <Btn disabled={off} onClick={() => (dialog.value = { kind: "import" })}>
                {t("导入…")}
              </Btn>
            )
          }
        >
          <List>
            {page.own.map((one, at) => (
              <ListRow key={at} class="mcp-row">
                <Tile mark={one.mark} />
                <Words
                  title={
                    <>
                      {one.name}
                      {one.tag && <i class="plg-chip">{one.tag}</i>}
                    </>
                  }
                  small={<span class="mono">{one.at}</span>}
                />
                <Cell>
                  <span title={one.paths}>{one.by}</span>
                </Cell>
              </ListRow>
            ))}
          </List>
          <p class="pf-lead after">{t("照常生效，不受以上开关控制")}</p>
        </Section>
      )}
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
  const [query, setQuery] = useState("");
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
  const wanted = query.trim().toLowerCase();
  const shown = range.projects.filter((one) => `${one.name}\n${one.place}`.toLowerCase().includes(wanted));
  return (
    <Section title={t("使用范围")}>
      <Card class="mcp-range">
        <Line title={range.empty ? t("仅所选项目") : range.text} note={range.empty ? range.text : range.tail} tone={range.empty ? "warn" : undefined}>
          <span class="seg" role="group" aria-label={t("使用范围")}>
            {[false, true].map((some) => (
              <button key={String(some)} class={some === range.some ? "on" : ""} aria-pressed={some === range.some} disabled={off} onClick={() => pick(some)}>
                {some ? t("仅所选项目") : t("所有项目")}
              </button>
            ))}
          </span>
        </Line>
        {range.some && range.many && (
          <Free>
            <FilterField value={query} placeholder={t("筛选项目")} onInput={setQuery} />
          </Free>
        )}
        {range.some && shown.length === 0 && <Nothing>{wanted ? t("没有匹配的项目") : t("暂无项目|仓库")}</Nothing>}
        {range.some &&
          shown.map((one) => (
            <label key={one.key} class="pf-line mcp-proj">
              <PCheck
                label=""
                on={one.on}
                disabled={off || one.last}
                onChange={(on) => void put(on ? [...(only ?? []), one.key] : (only ?? []).filter((key) => key !== one.key))}
              />
              <Name title={one.name} note={one.place} />
            </label>
          ))}
      </Card>
    </Section>
  );
}

function OnePage(props: { id: string; off: boolean }) {
  const { id, off } = props;
  const now = Date.now();
  const one = raw.value ? read<One | null>(mcp_one(raw.value, id, checking.value, now, offsetAt(now))) : null;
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
  const busy = row.state.tone === "busy";
  const side = !row.asked && (
    <>
      <RefreshButton busy={busy} title={t("检查连接")} disabled={off || busy} onClick={() => void check([id])} />
      {row.plugin ? (
        <Aside onClick={() => go("/manage/plugins")}>{t("管理插件")}</Aside>
      ) : (
        <button
          class="ib"
          title={t("更多")}
          disabled={off}
          onClick={(event) =>
            menu(event.currentTarget, [{ text: t("编辑…"), run: () => edit(id) }, { sep: true }, { text: t("删除…"), danger: true, run: () => void remove(id) }], { end: true, min: 140 })
          }
        >
          <Icon name="more" />
        </button>
      )}
    </>
  );
  return (
    <PrefPage title={row.name} note={one.note} side={side} onBack={() => go(HOME)} class="mcp">
      {row.state.strip && (
        <div class="mcp-strip">
          <Strip icon={row.asked ? "shieldAlert" : row.state.tone === "bad" ? "circleX" : "triangleAlert"} tone={tone(row.state)}>
            <span>{row.state.strip}</span>
            <ActButton row={row} off={off} />
          </Strip>
        </div>
      )}
      <Section title={t("连接|标题")}>
        <Card>
          {row.plugin ? (
            <Line title={t("来源")}>
              <span>{row.at}</span>
            </Line>
          ) : (
            <Line title={one.cmd ? t("命令") : t("网址")} note={one.transport === "SSE" ? "SSE" : undefined}>
              <code class="mcp-at">{row.at}</code>
            </Line>
          )}
          {one.vars.map((value) => (
            <Line key={value.name} title={<span class="mono">{value.name}</span>}>
              <span class={`mcp-at ${value.missing ? "warn" : ""}`}>{value.shown}</span>
              {value.secret && !row.plugin && !row.asked && (
                <Btn disabled={off} onClick={() => edit(id)}>
                  {value.missing ? t("填写…") : t("更改…")}
                </Btn>
              )}
            </Line>
          ))}
          {one.signed && (
            <Line title={t("登录")}>
              <span class={`mcp-signed ${one.expired ? "warn" : ""}`}>{one.signed}</span>
              {can("mcp_login") && (
                <Btn busy={signing.value === id} disabled={off || signing.value !== ""} onClick={() => void (one.expired ? login(row) : logout(id))}>
                  {one.expired ? t("登录…") : t("退出登录")}
                </Btn>
              )}
            </Line>
          )}
        </Card>
      </Section>
      {!row.asked && (
        <Section title={t("由 Kuai 启动时使用")}>
          <Card>
            {row.seats.map((seat) => (
              <div key={seat.id} class="pf-line mcp-prog">
                <Logo name={seat.logo} />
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

/** 加粘贴的第 `index` 条，或者常用的 `common`；有要填的先开对话框，不然直接加。 */
async function add(index: number, common: string, ask: boolean, stay: boolean): Promise<string> {
  if (ask) {
    dialog.value = { kind: "form", draft: read(mcp_draft_new(typed.value, index, common)), add: !stay };
    return "";
  }
  try {
    saved(await call("mcp.save", JSON.parse(mcp_save_new(typed.value, index, common)) as object), "");
  } catch (err) {
    return reason(err);
  }
  if (!stay) go(HOME);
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
function Pasted(props: { entries: Entry[]; off: boolean }) {
  const { entries } = props;
  const many = entries.length > 1;
  const [skipped, setSkipped] = useState<number[]>([]);
  const [failed, setFailed] = useState<Record<number, string>>({});
  const [busy, setBusy] = useState(false);
  const off = props.off || busy;
  const on = (index: number) => !entries[index].has && !skipped.includes(index);
  const picked = entries.map((_, index) => index).filter(on);
  const run = async (list: number[], stay: boolean) => {
    setBusy(true);
    let bad = false;
    for (const index of list) {
      const why = await add(index, "", !many && entries[index].ask, stay);
      if (why) bad = true;
      setFailed((all) => ({ ...all, [index]: why }));
    }
    setBusy(false);
    if (many && !bad) go(HOME);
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
                <Btn disabled={off} onClick={() => void add(index, "", true, true)}>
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

/** 停手多久（毫秒）才去官方目录里搜 */
const PAUSE = 400;

/** 官方目录里搜 `query` 的结果：还没回来的 `got`、`error` 都空着。换了词，先发出去的不会盖掉后来的。 */
function useMarket(query: string) {
  const [found, setFound] = useState({ query: "", got: "", error: "" });
  const turn = useRef(0);
  const ask = async (pause: number) => {
    const mine = ++turn.current;
    setFound({ query, got: "", error: "" });
    await sleep(pause);
    if (mine !== turn.current) return;
    const now = await call("mcp.market", { query }).then(
      (got) => ({ query, got: JSON.stringify(got), error: "" }),
      (err) => ({ query, got: "", error: reason(err) }),
    );
    if (mine === turn.current) setFound(now);
  };
  useEffect(() => {
    if (query) void ask(PAUSE);
    return () => void turn.current++;
  }, [query]);
  return { found: found.query === query ? found : { query, got: "", error: "" }, again: () => void ask(0) };
}

/** 官方目录里搜到的；正在搜、没有、没读到分开写。 */
function Market(props: { query: string; off: boolean }) {
  const { found, again } = useMarket(props.query);
  const list = found.got ? read<Listed[]>(mcp_market(raw.value, found.got)) : [];
  const pick = (index: number) => {
    const draft = read<Draft | null>(mcp_market_draft(found.got, index));
    if (draft) dialog.value = { kind: "form", draft, add: true };
  };
  return (
    <Section title={t("官方 MCP 目录")}>
      <List>
        {!found.got && !found.error && (
          <p class="mcp-said">
            <i class="spin sm" />
            {t("正在搜索…")}
          </p>
        )}
        {found.error && (
          <p class="mcp-said">
            <span>{tf("读取失败：{err}", { err: found.error })}</span>
            <Btn disabled={props.off} onClick={again}>
              {t("重试")}
            </Btn>
          </p>
        )}
        {found.got && list.length === 0 && <Nothing>{t("没有匹配的服务")}</Nothing>}
        {list.map((one, index) => (
          <ListRow key={one.publisher} class="mcp-row tall">
            <Tile mark={one.mark} />
            <span class="mcp-entry">
              <b>
                {one.name}
                <small class="mcp-by" title={one.publisher}>
                  {one.publisher}
                </small>
              </b>
              {one.about && <small>{one.about}</small>}
              {one.able || one.has ? <code>{one.at}</code> : <small>{one.at}</small>}
            </span>
            {one.has ? (
              <Cell>{t("已添加")}</Cell>
            ) : one.able ? (
              <Btn disabled={props.off} onClick={() => pick(index)}>
                {t("添加…")}
              </Btn>
            ) : (
              one.site && (
                <a class="btn h24" href={one.site} target="_blank" rel="noreferrer">
                  {t("打开项目网页")}
                </a>
              )
            )}
          </ListRow>
        ))}
      </List>
    </Section>
  );
}

function AddPage(props: { off: boolean }) {
  const [busy, setBusy] = useState("");
  useEffect(() => () => void (typed.value = ""), []);
  const view = raw.value ? read<Add>(mcp_add(raw.value, typed.value)) : null;
  const query = can("mcp_login") ? (view?.query ?? "") : "";
  const off = props.off || busy !== "";
  const pick = async (name: string, ask: boolean) => {
    setBusy(ask ? "" : name);
    const why = await add(0, name, ask, false);
    setBusy("");
    if (why) fail(why);
  };
  const clear = (event: KeyboardEvent) => {
    if (event.key !== "Escape" || !typed.value) return;
    event.stopPropagation();
    typed.value = "";
  };
  const bar = <FilterField search class="mcp-find" box={autofocus} value={typed.value} placeholder={t("搜索，或粘贴网址、命令、JSON 配置")} onInput={(text) => (typed.value = text)} onKeyDown={clear} />;
  return (
    <PrefPage title={t("添加 MCP 服务")} onBack={() => go(HOME)} bar={bar} wide class="mcp">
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
      {view && view.entries.length > 0 && <Pasted key={typed.value} entries={view.entries} off={off} />}
      {view?.none && !query && (
        <List>
          <Nothing>{view.none}</Nothing>
        </List>
      )}
      {view && view.common.length > 0 && (
        <Section title={t("常用|服务")}>
          <div class="mcp-cards">
            {view.common.map((one) => (
              <div key={one.name} class="mcp-card">
                <Tile mark={one.mark} />
                <span class="ly-words" title={[one.about, one.need].filter(Boolean).join("\n")}>
                  <b>{one.name}</b>
                  <small>{one.about}</small>
                </span>
                {one.has ? (
                  <Cell>{t("已添加")}</Cell>
                ) : (
                  <Btn busy={busy === one.name} disabled={off} onClick={() => void pick(one.name, one.ask)}>
                    {one.ask ? t("添加…") : t("添加")}
                  </Btn>
                )}
              </div>
            ))}
          </div>
        </Section>
      )}
      {query && <Market query={query} off={off} />}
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
 */
function LoginDialog(props: { id: string; name: string; begun: Begun; onClose: () => void }) {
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
      take(await now.live.call("mcp.login.finish", { login: now.started.login, url }));
      props.onClose();
    });
    if (!done && !gone.current) setOver(true);
  };
  const again = async () => {
    if (busy.current) return;
    const done = await run(async () => {
      if (now.ear) {
        setNow({ ...now, ear: null });
        await sleep(FREED);
      }
      const next = await begin(props.id);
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
    const ask = read<object | null>(mcp_login_client(raw.value, props.id, client, secret));
    if (!ask) return setBad(t("此服务由插件提供，无法填写客户端"));
    if (await run(async () => take(await call("mcp.save", ask)))) await again();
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
  const lost = link.value.phase !== "live" || connection() !== now.live;
  useEffect(() => {
    if (!lost || busy.current || view.client) return;
    if (now.ear) setNow({ ...now, ear: null });
    setOver(true);
    setBad(t("主机未连接"));
  }, [lost]);

  const paste = () => back.trim() && void finish(back.trim());
  return (
    <Dialog title={view.title} onClose={props.onClose} width={480} closable={!waiting} pinned changed={view.client && (client !== "" || secret !== "")} class="mdlg mcp-dlg">
      <div class="mcp-login">
        <p class="dbody">{view.text}</p>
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
            {opened && now.ear && !over && (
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

/** 导入各程序已有的：逐条选，复制还是移到 Kuai，做完逐条写结果。 */
function ImportDialog(props: { onClose: () => void }) {
  const [chosen, setChosen] = useState<{ key: string; on: boolean; pick: number }[]>([]);
  const [move, setMove] = useState(false);
  const [waiting, setWaiting] = useState(false);
  const [bad, setBad] = useState("");
  const [done, setDone] = useState<Took[] | null>(null);
  /** 交给主机，回来的逐条写成字；没成的返回 null */
  const send = async (ask: object): Promise<Took[] | null> => {
    setWaiting(true);
    setBad("");
    try {
      const got = await call<{ board: unknown }>("mcp.import", ask);
      const list = read<Took[]>(mcp_took(JSON.stringify(got), move));
      saved(got.board, "");
      return list;
    } catch (err) {
      setBad(reason(err));
      return null;
    } finally {
      setWaiting(false);
    }
  };
  if (done) {
    const retry = async (at: number) => {
      const got = await send(JSON.parse(mcp_retry(JSON.stringify(done[at].pick), move)) as object);
      if (got?.[0]) setDone(done.map((one, index) => (index === at ? got[0] : one)));
    };
    return (
      <Dialog title={t("导入结果")} onClose={props.onClose} width={560} closable={!waiting} class="mdlg mcp-dlg">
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
  const { view, ask } = read<{ view: Import; ask: object }>(mcp_import(raw.value, JSON.stringify(chosen), move));
  const set = (key: string, part: { on?: boolean; pick?: number }) => {
    const now = view.groups.find((one) => one.key === key);
    if (now) setChosen((all) => [...all.filter((one) => one.key !== key), { key, on: now.on, pick: now.pick, ...part }]);
  };
  const ways: [boolean, string, string][] = [
    [false, t("复制"), t("原程序继续使用自身配置，其他程序使用 Kuai 中的")],
    [true, t("移到 Kuai"), t("从原程序的配置中移除并备份，不经 Kuai 启动时无法使用")],
  ];
  return (
    <Dialog title={t("导入已有的配置")} onClose={props.onClose} width={560} closable={!waiting} changed={chosen.length > 0} class="mdlg mcp-dlg">
      <div class="mcp-imp">
        {view.groups.map((group) => (
          <div key={group.key}>
            <div class="mcp-gh">
              <PCheck label={group.name} on={group.on} onChange={(on) => set(group.key, { on })} />
              <small>{group.note}</small>
            </div>
            {group.choices.length === 1 ? (
              <ChoiceBody choice={group.choices[0]} />
            ) : (
              <div class="mcp-two">
                {group.choices.map((choice, at) => (
                  <button key={at} type="button" class={at === group.pick ? "on" : ""} aria-pressed={at === group.pick} disabled={!group.on} onClick={() => set(group.key, { pick: at })}>
                    <span>
                      <Logo name={choice.logo} />
                      {choice.by}
                    </span>
                    <ChoiceBody choice={choice} />
                  </button>
                ))}
              </div>
            )}
          </div>
        ))}
      </div>
      <div class="dopts" role="radiogroup">
        {ways.map(([take, title, note]) => (
          <button key={title} type="button" role="radio" aria-checked={take === move} class={`dopt ${take === move ? "on" : ""}`} onClick={() => setMove(take)}>
            <i class="radio" />
            <span>
              <b>{title}</b>
              <small>{note}</small>
            </span>
          </button>
        ))}
      </div>
      {(view.drops.length > 0 || view.keeps.length > 0) && (
        <div class="mcp-drops">
          {[...view.drops, ...view.keeps].map((line, at) => (
            <span key={at}>{line}</span>
          ))}
        </div>
      )}
      {bad && <p class="dbad">{bad}</p>}
      <div class="dbtns">
        <Cancel disabled={waiting} />
        <button class="btn pri" disabled={waiting || view.count === 0} onClick={() => void send(ask).then((list) => list && setDone(list))}>
          {tf("导入 {n} 个", { n: view.count })}
        </button>
      </div>
    </Dialog>
  );
}

function ChoiceBody(props: { choice: Import["groups"][number]["choices"][number] }) {
  const { choice } = props;
  return (
    <span class="mcp-cb" title={choice.paths}>
      <code>{choice.at}</code>
      {choice.vars && <small>{choice.vars}</small>}
    </span>
  );
}

/** 确认 AI 加的、改的：写出全部内容，「移除」「允许」。 */
function AllowDialog(props: { id: string; onClose: () => void }) {
  const [waiting, setWaiting] = useState(false);
  // 看到的是打开时的那一版：之后又变了的，主机不认，重新来过
  const [found] = useState(() => read<{ view: Allow; ask: object } | null>(mcp_allow(raw.value, props.id)));
  useEffect(() => {
    if (!found) props.onClose();
  }, []);
  if (!found) return null;
  const { view, ask } = found;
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
        <button class="btn ghost dgr mcp-left" disabled={waiting} onClick={() => void run("mcp.remove", { id: view.id })}>
          {t("移除")}
        </button>
        <Cancel disabled={waiting} />
        <button class="btn pri" disabled={waiting} onClick={() => void run("mcp.allow", ask, () => void check([view.id]))}>
          {t("允许")}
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
    case "import":
      return <ImportDialog onClose={close} />;
    case "allow":
      return <AllowDialog id={now.id} onClose={close} />;
    case "login":
      return <LoginDialog id={now.id} name={now.name} begun={now.begun} onClose={close} />;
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
    if (none) go("/manage", true);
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
