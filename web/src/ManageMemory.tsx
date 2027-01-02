// 设置 → 记忆（同电脑版 fr-app/src/memory_page.rs）：总开关、使用范围、各项目的记忆、自动整理的设置；一个项目的各条，
// 会话右侧栏点开的是同一个部件；开启、选项目、与其他项目共用、整理、整理的进度和结果（同一个）、新建和编辑的对话框。写什么字
// 都由核心定（`fr_front::memory`），这里只画、只调接口。记忆变了、整理有进展，主机都推一次（`sync_turn`），照着重读。
import { ByHost, type Desk, type Host, useHosts } from "./byHost";
import { signal } from "@preact/signals";
import type { ComponentChildren } from "preact";
import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import type { FileView } from "./chat-types";
import {
  mem_book,
  mem_chosen,
  mem_found,
  mem_home,
  mem_kinds,
  mem_model_note,
  mem_note,
  mem_peers,
  mem_progress,
  mem_ready,
  mem_removal,
  mem_save,
  mem_seat,
  mem_set,
  mem_setup,
  mem_share,
  mem_sharing,
  mem_side,
  mem_tidied,
  mem_tidy_label,
  mem_tidying,
  mem_turning_off,
  mem_turning_on,
} from "./core/fr_web";
import { Markdown } from "./ChatRows";
import { ApiError } from "./conn";
import { lang, t, tf } from "./i18n";
import { Icon, ProgramIcon } from "./icons";
import { Cell, CreateButton, FilterField, FormLine, MoreButton, PageHead, Strip } from "./lay";
import { openDir } from "./openPath";
import { type AiNow, type AiSeat, OneshotPanel, PickDrop, PickRow } from "./pick";
import { DiffFile } from "./PluginBlocks";
import { Aside, Btn, Card, Drop, Free, Line, List, ListRow, Nothing, PrefPage, Section } from "./prefs";
import { ItemDialog, ItemNames, ItemPick, type PickItem, type PickOffer } from "./repoPick";
import { call, can, core, generation, go, link, narrow, route, tick } from "./state";
import { useSync, withAlso } from "./sync";
import { attempt, autofocus, Cancel, Check, confirm, Dialog, fail, type MenuEntry, reason, say, Switch } from "./ui";
import { offsetAt } from "./zone";
import "./manageMemory.css";

// 下面几样同核心 `fr_front::memory` 里的（去掉名字前面的 Mem）
interface Project {
  key: string;
  name: string;
  dir: string;
  on: boolean;
  line: string;
  mates: string;
  full: string;
  talks: string;
  asked: string;
  trouble: string;
  /** 是没成，要提醒；用户自己取消的不是 */
  warn: boolean;
  halted: boolean;
  run: string;
  news: boolean;
  /** 整理的按钮写什么；没有能整理的空着 */
  tidy: string;
  open: boolean;
}
interface Home {
  on: boolean;
  note: string;
  all: boolean;
  names: { key: string; name: string; host: string }[];
  names_none: string;
  names_add: string;
  rows: Project[];
  idle: string;
  filter: boolean;
  busy: boolean;
  pending: Pending[];
  programs: { id: string; name: string; logo: string; on: boolean; note: string }[];
}
/** 还用不上记忆的程序；`ask` 同 MCP 页的那个确认框 */
interface Pending {
  id: string;
  title: string;
  note: string;
  ask: Ask;
}
interface Pick {
  value: number;
  label: string;
  on: boolean;
}
interface Setup {
  auto: boolean;
  every: string;
  everys: Pick[];
  floor: string;
  floors: Pick[];
  model: string;
  follow: string;
  follows: boolean;
  seats: AiSeat[];
  now: AiNow;
  slow: string;
}
interface By {
  text: string;
  logo: string;
}
interface Item {
  name: string;
  about: string;
  by: By;
  when: string;
  mark: string;
  warn: boolean;
  pinned: boolean;
  archived: boolean;
  only: string;
  host: string;
  sync: string;
}
interface Group {
  title: string;
  items: Item[];
}
interface BookView {
  project: Project;
  note: string;
  last: string;
  full: string;
  held: string;
  holds: string[];
  fresh: string;
  live: number;
  kept: number;
  lives: Group[];
  keeps: Group[];
  edit: boolean;
  tidied: boolean;
  busy: boolean;
  files: string;
  seats: { host: string; dir: string; live: boolean }[];
  fors: { machine: string; label: string }[];
}
interface Note {
  name: string;
  about: string;
  kind: string;
  code: string;
  by: By;
  when: string;
  file: string;
  quote: string;
  text: string;
  rev: string;
  tied: string;
  tie: string;
  tie_to: string;
  /** 「dev 上的修改已被较新版本取代」；没有的空着 */
  replaced: string;
  others: { id: string; title: string; about: string; quote: string; text: string }[];
}
interface Draft {
  name: string;
  rev: string;
  about: string;
  code: string;
  text: string;
}
interface Ask {
  title: string;
  body: string;
  action: string;
}
interface Way {
  code: string;
  title: string;
  note: string;
}
interface Step {
  at: number;
  tag: string;
  about: string;
  was: string;
  why: string;
  state: string;
  undo: boolean;
  accept: boolean;
  view: FileView;
}
interface Tidied {
  title: string;
  trouble: string;
  again: string;
  line: string;
  left: string;
  steps: Step[];
  undo: boolean;
}

/** 正在做的一次整理 */
interface Run {
  since: number;
  line: string;
  title: string;
  about: string;
  parts: Part[];
}
/** 其中一批 */
interface Part {
  name: string;
  said: string;
  state: "wait" | "run" | "done";
  talks: { title: string; note: string }[];
  ops: { tag: string; about: string }[];
  none: string;
}

// 主机给的里面要直接看的几样，别的原样交给核心
/** 一个项目（`Place`） */
export interface Place {
  key: string;
  name: string;
  dir: string;
  on: boolean;
  /** 上次整理没做完的原因；做完了的没有 */
  trouble?: string;
}
interface RawBook {
  /** 总开关 */
  main: boolean;
  place: Place;
  items: { name: string; about: string; rev: string; archived: boolean; pinned: boolean }[];
}
interface RawShelf {
  projects: Place[];
  setup: object;
  run?: { since: number };
  /** 共用设置的各台；没有别的主机时可能没有 */
  hosts?: { machine: string; live: boolean }[];
}

const read = <T,>(text: string) => JSON.parse(text) as T;
const now = (): [number, number] => {
  const at = Date.now();
  return [at, offsetAt(at)];
};

// ---------- 主机上的 ----------

/** 主机回的那一份（原样的 JSON）；没读到过是空的，读到之前留着上次的 */
const raw = signal("");
/** 没读到的原因 */
const error = signal("");
/** 一次性问答用哪家（`oneshot.get` 的回答）；没读到是空的 */
const oneshot = signal("");
/** 筛选框里写的 */
const filter = signal("");

/** 哪个项目：键，或者主机上的目录（会话开在的）；`on` 是看哪台上的（机器标识），没有的是看着的这台 */
export type At = { key: string; on?: string } | { dir: string };
/** 从哪个会话点开的 */
export interface From {
  id: string;
  title: string;
}

/** 开着的对话框 */
type Open =
  | { kind: "on" }
  | { kind: "names" }
  | { kind: "share"; key: string }
  | { kind: "tidy"; place: Place; from?: From }
  /** 进度、结果；`since`：刚开始的那一次什么时候开始的 */
  | { kind: "result"; key: string; since?: number }
  | { kind: "edit"; key: string; note?: Note; done: (name: string) => void }
  | null;
const dialog = signal<Open>(null);

function accept(shelf: unknown): void {
  raw.value = JSON.stringify(shelf);
  error.value = "";
}

export function loadMemory(): Promise<void> {
  if (link.value.phase !== "live" || !can("memory")) return Promise.resolve();
  return call("memory.list").then(accept, (err) => void (error.value = reason(err)));
}

/** 看着的这台上的 */
const here: Desk = {
  get raw() {
    return raw.value;
  },
  call,
  take: accept,
  load: loadMemory,
};

/** 别的主机上的（按机器标识），也由看着的这台答：那台没连着也看得到 */
const others = new Map<string, { raw: ReturnType<typeof signal<string>>; round: number }>();

function there(machine: string): { desk: Desk; live: boolean } {
  let one = others.get(machine);
  if (!one || one.round !== generation.value) others.set(machine, (one = { raw: signal(""), round: generation.value }));
  const { raw: got } = one;
  const take = (shelf: unknown) => void (got.value = JSON.stringify(shelf));
  const load = () => call("memory.list", { on: machine }).then(take, (err) => console.warn("memory.list", err));
  const live = raw.value !== "" && !!read<RawShelf>(raw.value).hosts?.find((host) => host.machine === machine)?.live;
  return {
    live,
    desk: {
      get raw() {
        return got.value ?? "";
      },
      call,
      take,
      load,
    },
  };
}

/** 左栏写的：开着几个项目、几个的索引满了（写在点上）。 */
export function memorySide(): { count: number; need: string } | null {
  void lang.value;
  return raw.value ? read(mem_side(raw.value)) : null;
}

/** 让主机做一件事，没成的说原因。回的是整份清单的 `shelf` 给真。 */
async function send(method: string, params: object, shelf = true): Promise<boolean> {
  try {
    const got = await call(method, params);
    if (shelf) accept(got);
    return true;
  } catch (err) {
    fail(reason(err));
    void loadMemory();
    return false;
  }
}

const placeIn = (shelf: string, key: string) => (shelf ? read<RawShelf>(shelf).projects.find((one) => one.key === key) : undefined);
const setupOf = () => (raw.value ? JSON.stringify(read<RawShelf>(raw.value).setup) : "");

// ---------- 点了做什么 ----------

const HOME = "/manage/memory";
/** `on`：看哪台上的（机器标识）。 */
export const memoryUrl = (key: string, on = "") => `${HOME}/s/${encodeURIComponent(on ? `${key}@${on}` : key)}`;

/** 开总开关：先选使用范围，问导不导入 Claude Code 已有的。 */
async function turnOn(): Promise<void> {
  if (!raw.value) await loadMemory();
  if (raw.value) dialog.value = { kind: "on" };
  else if (error.value) fail(error.value);
}

async function turnOff(): Promise<void> {
  if (await confirm(read<Ask>(mem_turning_off()))) await send("memory.switch", { on: false });
}

/** 总开关开着。 */
export const bookMain = (book: string): boolean => read<RawBook>(book).main;

/** 一个项目用不用记忆。 */
const use = (key: string, used: boolean) => send("memory.switch", { key, used });

/** 右侧栏、一个项目的页面上点的：总开关关着的开它，开着的用上这个项目。 */
export async function putToUse(book: string): Promise<void> {
  const { main, place } = read<RawBook>(book);
  if (!main) return turnOn();
  if (await use(place.key, true)) say({ text: t("已在此项目中使用，重启会话后生效"), done: true });
}

/** 项目的「⋯」里：和谁共用、不用了。 */
const projectItems = (key: string): MenuEntry[] => [
  { text: t("与其他项目共用…"), run: () => void (dialog.value = { kind: "share", key }) },
  { text: t("不在此项目中使用"), run: () => void use(key, false) },
];

/** 自动整理的一项，选程序、模型。先照改了的画。 */
async function setUp(change: object): Promise<void> {
  if (!raw.value) return;
  const next = read<object>(mem_set(setupOf(), JSON.stringify(change)));
  raw.value = JSON.stringify({ ...read<RawShelf>(raw.value), setup: next });
  await send("memory.setup", next);
}

const cancel = () => void send("memory.cancel", {});

/** 只认自己配置文件的程序：同意往里写，再读一遍清单。 */
async function allow(one: Pending): Promise<void> {
  if (!(await confirm({ title: one.ask.title, body: one.ask.body, action: one.ask.action }))) return;
  if (await send("mcp.agree", { program: one.id, on: true }, false)) void loadMemory();
}

// ---------- 小件 ----------

/** 谁写的：程序带图标。 */
const Who = (props: { by: By }) => (
  <span class="mem-by">
    {props.by.logo && <ProgramIcon icon={props.by.logo} />}
    <span>{props.by.text}</span>
  </span>
);

/** 几种办法里选一个，带着各自的后果。 */
function Ways(props: { name: string; list: Way[]; now: string; disabled: boolean; onPick: (code: string) => void }) {
  return (
    <div class="mem-ways" role="radiogroup">
      {props.list.map((one) => (
        <label key={one.code}>
          <input type="radio" name={props.name} checked={one.code === props.now} disabled={props.disabled} onChange={() => props.onPick(one.code)} />
          <span>
            <b>{one.title}</b>
            <small>{one.note}</small>
          </span>
        </label>
      ))}
    </div>
  );
}

/** 整理用哪家程序、哪个模型：沿用一次性问答的，或者另选。选好存在主机上，自动、手动的都用它。 */
function Writer(props: { off: boolean }) {
  useEffect(() => {
    if (!raw.value) void loadMemory();
    call("oneshot.get", {}).then(
      (got) => (oneshot.value = JSON.stringify(got)),
      () => undefined,
    );
  }, [generation.value]);
  const setup = setupOf();
  const view = setup ? read<Setup>(mem_setup(setup, oneshot.value)) : null;
  const { seats = [], now } = view ?? {};
  return (
    <PickDrop plain align="right" label={t("使用的模型")} disabled={props.off || !view || !oneshot.value} text={<span class="tx">{view?.model ?? t("正在读取…")}</span>}>
      {(close) =>
        view && (
          <OneshotPanel
            setting={oneshot.value}
            now={now!}
            head={
              <PickRow
                on={view.follows}
                onClick={() => {
                  close();
                  void setUp({ program: "" });
                }}
              >
                <span class="pline">
                  <span class="pn">{view.follow}</span>
                </span>
              </PickRow>
            }
            onSet={({ seat, model, effort, tier }) => setUp({ program: seats.find((one) => one.id === seat)?.program ?? "", seat, model, effort, tier })}
          />
        )
      }
    </PickDrop>
  );
}

/** 整理用的程序想得深的，提醒一句一批要几分钟。 */
function Slow() {
  const setup = setupOf();
  const slow = setup && oneshot.value ? read<Setup>(mem_setup(setup, oneshot.value)).slow : "";
  return slow ? <p class="mem-said">{slow}</p> : null;
}

/** `going` 时每秒重画一次：写着用了多久。 */
function useTicking(going: boolean): void {
  const [, beat] = useState(0);
  useEffect(() => {
    if (!going) return;
    const timer = window.setInterval(() => beat((n) => n + 1), 1000);
    return () => window.clearInterval(timer);
  }, [going]);
}

/** 正在整理的是 `book` 这个项目：做到哪了。 */
const runOf = (book: string): Run | null => {
  const run = book && mem_progress(book, ...now());
  return run ? read<Run>(run) : null;
};

const waiting = () => error.value || (link.value.phase === "live" ? t("正在读取…") : t("主机未连接"));

// ---------- 清单 ----------

/** `host`：别的主机上的。 */
function ProjectRow(props: { row: Project; busy: boolean; off: boolean; host?: Host }) {
  const { row, off, host } = props;
  const place = placeIn(host?.desk?.raw ?? raw.value, row.key);
  /** 行里的按钮：不打开这一行 */
  const alone = (run: () => void) => (event: MouseEvent) => {
    event.stopPropagation();
    run();
  };
  return (
    <ListRow class="mem-row" onClick={row.open ? () => go(memoryUrl(row.key, host?.id)) : undefined}>
      <Icon name="folderGit" />
      <span class="ly-words">
        <b>
          {row.name}
          {row.dir && (
            <small class="mono" title={row.dir}>
              <bdi>{row.dir}</bdi>
            </small>
          )}
        </b>
        <small title={row.mates || row.line}>{row.line}</small>
        {row.trouble && (
          <small class={row.warn ? "warn" : ""} title={row.trouble}>
            {row.trouble}
          </small>
        )}
      </span>
      {row.full && <Cell tone="warn">{row.full}</Cell>}
      {row.asked && <Cell tone="warn">{row.asked}</Cell>}
      {row.talks && <Cell>{row.talks}</Cell>}
      {row.run && (
        <Cell>
          <i class="spin sm" />
          {row.run}
        </Cell>
      )}
      {row.run && (
        <Btn disabled={off} onClick={alone(cancel)}>
          {t("取消")}
        </Btn>
      )}
      {(row.run || row.news || row.halted) && (
        <Btn disabled={off} onClick={alone(() => (dialog.value = { kind: "result", key: row.key }))}>
          {row.run ? t("查看进度") : t("查看结果")}
        </Btn>
      )}
      {row.tidy && place && (
        <Btn disabled={off || props.busy} onClick={alone(() => (dialog.value = { kind: "tidy", place }))}>
          {row.tidy}
        </Btn>
      )}
      {row.on ? (
        <span onClick={(event) => event.stopPropagation()}>
          <MoreButton disabled={off} items={() => projectItems(row.key)} />
        </span>
      ) : (
        <Btn disabled={off} onClick={alone(() => void use(row.key, true))}>
          {t("使用")}
        </Btn>
      )}
    </ListRow>
  );
}

/** 总开关、使用范围，范围的名单是一个个小牌。 */
function MainCard(props: { page: Home; off: boolean }) {
  const { page, off } = props;
  const names = page.names.map((one): PickItem => ({ id: one.key, name: one.host ? `${one.name} · ${one.host}` : one.name, note: "", groups: [] }));
  const chosen = names.map((one) => one.id);
  return (
    <Card>
      <Line title={t("使用记忆")} note={page.note}>
        <Switch small label={t("使用记忆")} on={page.on} disabled={off} onChange={(on) => void (on ? turnOn() : turnOff())} />
      </Line>
      {page.on && (
        <Line title={t("使用范围")} note={page.all ? t("包括以后添加的项目") : undefined}>
          <span class="seg" role="group" aria-label={t("使用范围")}>
            {[true, false].map((all) => (
              <button
                key={String(all)}
                class={all === page.all ? "on" : ""}
                aria-pressed={all === page.all}
                disabled={off}
                onClick={() => all !== page.all && void send("memory.switch", { range: all ? "all" : "picked" })}
              >
                {all ? t("所有项目") : t("仅所选项目")}
              </button>
            ))}
          </span>
        </Line>
      )}
      {page.on && (
        <Free>
          <ItemNames
            items={names}
            chosen={chosen}
            empty={page.names_none}
            warn={!page.all}
            disabled={off}
            // 排除的去掉就是用，选着的去掉就是不用
            onDrop={(key) => void use(key, page.all)}
          >
            <Btn disabled={off} onClick={() => (dialog.value = { kind: "names" })}>
              {page.names_add}
            </Btn>
          </ItemNames>
        </Free>
      )}
    </Card>
  );
}

function ListPage(props: { off: boolean }) {
  const { off } = props;
  // 开关、整理的设置各台共用，项目按主机列
  const hosts = useHosts("memory.list", "memory", here, there);
  const page = raw.value ? read<Home>(mem_home(raw.value, filter.value)) : null;
  const many = hosts.length > 1;
  const homes = many ? hosts.map((host) => (host.desk?.raw ? read<Home>(mem_home(host.desk.raw, filter.value)) : null)) : [];
  // 哪台上都没有了的：仓库删了，主机移除了
  const orphans = many ? (page?.rows.filter((row) => !row.dir) ?? []) : [];
  const filters = page?.filter || homes.some((home) => home?.filter);
  return (
    <PrefPage title={t("记忆")} note={t("同一项目中，各程序共用一份")} back="/settings" wide class="mem">
      {!page && (
        <List>
          <Nothing>{waiting()}</Nothing>
        </List>
      )}
      {page && (
        <Section>
          {error.value && <Nothing>{error.value}</Nothing>}
          <MainCard page={page} off={off} />
        </Section>
      )}
      {page && page.pending.length > 0 && (
        <Section>
          <Card>
            {page.pending.map((one) => (
              <Line key={one.id} title={one.title} note={one.note}>
                <Btn disabled={off} onClick={() => void allow(one)}>
                  {t("允许…")}
                </Btn>
              </Line>
            ))}
          </Card>
        </Section>
      )}
      {page?.on && (
        <ByHost
          hosts={hosts}
          title={t("项目|记忆")}
          none={filter.value.trim() ? t("没有匹配的项目") : t("暂无记忆")}
          stays
          top={filters && <FilterField class="mem-find" value={filter.value} placeholder={t("筛选项目")} onInput={(text) => (filter.value = text)} />}
          rest={
            orphans.length > 0 && {
              title: t("仓库已不在各主机上"),
              part: { count: orphans.length, rows: orphans.map((row) => <ProjectRow key={row.key} row={row} busy={page.busy} off={off} />) },
            }
          }
          part={(host) => {
            const home = host ? homes[hosts.indexOf(host)] : page;
            if (!home) return null;
            const rows = home.rows.filter((row) => !many || row.dir);
            const other = host && !host.me ? host : undefined;
            return { count: rows.length, side: home.idle && <Cell>{home.idle}</Cell>, rows: rows.map((row) => <ProjectRow key={row.key} row={row} busy={home.busy} off={off} host={other} />) };
          }}
        />
      )}
      {page?.on && <SetupSection off={off} />}
      {page?.on && page.programs.length > 0 && (
        <Section title={t("AI 程序")}>
          <Card>
            {page.programs.map((one) => (
              <Line
                key={one.id}
                title={
                  <span class="mem-program">
                    <ProgramIcon icon={one.logo} />
                    {one.name}
                    {one.note && <small title={one.note}>{one.note}</small>}
                  </span>
                }
              >
                <Switch small label={one.name} on={one.on} disabled={off} onChange={(used) => void send("memory.switch", { program: one.id, used })} />
              </Line>
            ))}
          </Card>
        </Section>
      )}
      {page?.on && <p class="pf-lead">{t("会话开始时只加载索引，正文在用到时读取。")}</p>}
    </PrefPage>
  );
}

function SetupSection(props: { off: boolean }) {
  const { off } = props;
  const view = read<Setup>(mem_setup(setupOf(), ""));
  const many = (read<RawShelf>(raw.value).hosts?.length ?? 0) > 1;
  const picks = (list: Pick[], run: (value: number) => object) => () => list.map((one): MenuEntry => ({ text: one.label, on: one.on, run: () => void setUp(run(one.value)) }));
  return (
    <Section title={t("自动整理")}>
      <Card>
        <Line title={t("自动整理")} note={many ? t("各主机整理自己的会话，没有新会话时不运行") : t("没有新会话时不运行")}>
          <Switch small label={t("自动整理")} on={view.auto} disabled={off} onChange={(auto) => void setUp({ auto })} />
        </Line>
        {view.auto && (
          <Line title={t("间隔")}>
            <Drop label={t("间隔")} text={view.every} disabled={off} items={picks(view.everys, (every) => ({ every }))} />
          </Line>
        )}
        {view.auto && (
          <Line title={t("额度低于此值时跳过")}>
            <Drop label={t("额度低于此值时跳过")} text={view.floor} disabled={off} items={picks(view.floors, (floor) => ({ floor }))} />
          </Line>
        )}
        <Line title={t("使用的模型")} note={mem_model_note(raw.value, oneshot.value)}>
          <Writer off={off} />
        </Line>
      </Card>
    </Section>
  );
}

// ---------- 一个项目 ----------

/** 读到的一个项目：`raw` 是原样的 JSON。记忆变了、重连了自己重读。 */
interface Book {
  raw: string;
  error: string;
  load: () => Promise<void>;
}

export function useBook(at: At): Book {
  const [got, setGot] = useState("");
  const [bad, setBad] = useState("");
  const round = useRef(0);
  const live = link.value.phase === "live";
  const turn = core()?.sync_turn() ?? 0;
  void tick.value;
  const load = async () => {
    const mine = ++round.current;
    try {
      const book = JSON.stringify(await call("memory.book", at));
      if (mine !== round.current) return;
      setGot(book);
      setBad("");
    } catch (err) {
      if (mine === round.current) setBad(reason(err));
    }
  };
  const key = JSON.stringify(at);
  useEffect(() => {
    if (live) void load();
  }, [key, live, generation.value, turn]);
  useEffect(() => () => void round.current++, []);
  return { raw: got, error: bad, load };
}

export const bookView = (book: string) => read<BookView>(mem_book(book, ...now()));
/** 右侧栏那一行写的 */
export const bookSeat = (book: string) => mem_seat(book);
export const bookPlace = (book: string) => read<RawBook>(book).place;
/** 有没有名叫 `name` 的一条 */
export const bookHas = (book: string, name: string) => read<RawBook>(book).items.some((one) => one.name === name);

/** 停手多久（毫秒）才去搜 */
const PAUSE = 250;

/** 在这个项目里搜 `query`，连归档的一起；没在搜是空的。 */
function useFound(at: At, query: string, book: string): { query: string; raw: string } | null {
  const [found, setFound] = useState<{ query: string; raw: string } | null>(null);
  const was = useRef("");
  useEffect(() => {
    if (!query) {
      was.current = "";
      return setFound(null);
    }
    let mine = true;
    const wait = query === was.current ? 0 : PAUSE;
    was.current = query;
    const timer = window.setTimeout(() => {
      call("memory.book", { ...at, query }).then(
        (got) => mine && setFound({ query, raw: JSON.stringify(got) }),
        (err) => mine && fail(reason(err)),
      );
    }, wait);
    return () => {
      mine = false;
      window.clearTimeout(timer);
    };
  }, [JSON.stringify(at), query, book]);
  return found;
}

/** 「⋯」里的几项。 */
export function moreItems(book: string, close?: () => void): MenuEntry[] {
  const view = bookView(book);
  const place = bookPlace(book);
  return [
    ...(view.tidied ? [{ text: t("上次整理的结果"), run: () => void (dialog.value = { kind: "result", key: place.key }) }] : []),
    ...(view.fresh ? [{ text: view.fresh, run: () => void send("memory.import", { key: place.key }) }] : []),
    ...(view.files ? [{ text: t("在文件页中打开"), run: () => (close?.(), void openDir(view.files, true)) }] : []),
    ...(place.on ? [{ sep: true as const }, ...projectItems(place.key)] : []),
  ];
}

export const tidyBook = (book: string, from?: From) => (dialog.value = { kind: "tidy", place: bookPlace(book), from });

/** 左边一列，右边是看着的那一条，上面是要留意的几句；管理页和会话里点开的共用。`onAdd`：「新建…」怎么开。 */
export function Pane(props: { at: At; book: Book; from?: From; adding?: { current: () => void }; note?: string }) {
  const { at, book } = props;
  const [kept, setKept] = useState(false);
  const [query, setQuery] = useState("");
  const [on, setOn] = useState(props.note ?? "");
  // 先看的那一条归档了：在另一边
  const first = !!props.note && !!book.raw && (read<RawBook>(book.raw).items.find((one) => one.name === props.note)?.archived ?? false);
  useEffect(() => void (first && setKept(true)), [first]);
  const [holds, setHolds] = useState(false);
  const found = useFound(at, query.trim(), book.raw);
  const off = link.value.phase !== "live";
  const small = narrow.value;
  const run = runOf(book.raw);
  useTicking(!!run);
  if (!book.raw) return <p class="mem-said">{book.error || (off ? t("主机未连接") : t("正在读取…"))}</p>;
  const view = bookView(book.raw);
  const whole = read<RawBook>(book.raw);
  const items = found ? read<Item[]>(mem_found(found.raw, ...now())) : (kept ? view.keeps : view.lives).flatMap((one) => one.items);
  const groups: Group[] = found ? (items.length > 0 ? [{ title: "", items }] : []) : kept ? view.keeps : view.lives;
  // 手机上先看列表，点了才看那一条
  const item = items.find((one) => one.name === on) ?? (small ? undefined : items[0]);
  const rev = [...(found ? read<RawBook>(found.raw).items : []), ...whole.items].find((one) => one.name === item?.name)?.rev ?? "";
  const show = (name: string) => {
    const target = whole.items.find((one) => one.name === name);
    // 刚存的还没到清单里：在使用中的那一边
    setKept(target?.archived ?? false);
    setQuery("");
    setOn(name);
  };
  const add = () => (dialog.value = { kind: "edit", key: whole.place.key, done: show });
  if (props.adding) props.adding.current = add;
  const { project } = view;
  const result = () => (dialog.value = { kind: "result", key: project.key });
  const news = project.news ? t("整理完成") : project.asked;
  const tab = (now: boolean, text: string, count: number) => (
    <button
      class={!found && kept === now ? "on" : ""}
      aria-pressed={!found && kept === now}
      onClick={() => {
        setKept(now);
        setQuery("");
      }}
    >
      {text} {count}
    </button>
  );
  const none = found ? tf("未找到「{query}」", { query: found.query }) : kept ? t("暂无归档|记忆") : t("暂无记忆");
  return (
    <div class="mem-pane">
      {book.error && <p class="mem-said bad">{book.error}</p>}
      {!project.on && (
        <Strip icon="info">
          <span>{whole.main ? t("未在此项目中使用，内容仅供查看。") : t("记忆未开启，内容仅供查看。")}</span>
          <Btn disabled={off} onClick={() => void putToUse(book.raw)}>
            {whole.main ? t("使用") : t("开启…")}
          </Btn>
        </Strip>
      )}
      {view.seats.length > 0 && (
        <div class="mem-seats">
          {view.seats.map((seat) => (
            <span key={`${seat.host} ${seat.dir}`} class={seat.live ? "" : "off"} title={seat.live ? seat.dir : `${seat.dir}\n${t("未连接")}`}>
              <b>{seat.host}</b>
              <code>
                <bdi>{seat.dir}</bdi>
              </code>
            </span>
          ))}
          {view.edit && (
            <Btn disabled={off} onClick={() => (dialog.value = { kind: "share", key: project.key })}>
              {t("与其他项目共用…")}
            </Btn>
          )}
        </div>
      )}
      {run && (
        <div class="ly-strip">
          <i class="spin sm" />
          <span class="mem-run">{run.line}</span>
          <Btn disabled={off} onClick={result}>
            {t("查看进度")}
          </Btn>
          <Btn disabled={off} onClick={cancel}>
            {t("取消")}
          </Btn>
        </div>
      )}
      {view.full && (
        <Strip icon="triangleAlert" tone="warn">
          <span>{view.full}</span>
          <Btn disabled={off || view.busy} onClick={() => tidyBook(book.raw, props.from)}>
            {mem_tidy_label()}
          </Btn>
        </Strip>
      )}
      {project.trouble && (
        <Strip icon={project.warn ? "triangleAlert" : "info"} tone={project.warn ? "warn" : undefined}>
          <span>{project.trouble}</span>
          {project.halted && (
            <Btn disabled={off} onClick={result}>
              {t("查看结果")}
            </Btn>
          )}
          {project.tidy && (
            <Btn disabled={off || view.busy} onClick={() => tidyBook(book.raw, props.from)}>
              {project.tidy}
            </Btn>
          )}
        </Strip>
      )}
      {news && (
        <Strip icon="sparkles">
          <span>{news}</span>
          <Btn disabled={off} onClick={result}>
            {t("查看结果")}
          </Btn>
        </Strip>
      )}
      {view.held && (
        <Strip icon="shieldAlert" tone="warn">
          <span>{view.held}</span>
          <Btn onClick={() => setHolds(!holds)}>{holds ? t("收起") : t("查看")}</Btn>
        </Strip>
      )}
      {view.held && holds && <p class="mem-holds">{view.holds.join("\n")}</p>}
      <div class="mem-two">
        {!(small && item) && (
          <div class="mem-list">
            <span class="seg">
              {tab(false, t("使用中|记忆"), view.live)}
              {tab(true, t("已归档"), view.kept)}
            </span>
            <FilterField search value={query} placeholder={t("搜索")} onInput={setQuery} />
            <div class="mem-items">
              {groups.map((group) => (
                <div key={group.title}>
                  {group.title && <h5>{group.title}</h5>}
                  {group.items.map((one) => (
                    <button key={one.name} type="button" class={one.name === item?.name ? "on" : ""} aria-current={one.name === item?.name} onClick={() => setOn(one.name)}>
                      <b title={one.about}>{one.about}</b>
                      <small>
                        <Who by={one.by} />
                        {one.host && <em>· {one.host}</em>}
                        <span>· {one.when}</span>
                        {one.mark && <i class={one.warn ? "warn" : ""}>{one.mark}</i>}
                      </small>
                    </button>
                  ))}
                </div>
              ))}
              {items.length === 0 && <p class="mem-said">{none}</p>}
            </div>
          </div>
        )}
        {item && <NoteView key={item.name} book={book.raw} place={whole.place} fors={view.fors} item={item} rev={rev} edit={view.edit} off={off} onShow={show} names={whole.items.map((one) => one.name)} onBack={small ? () => setOn("") : undefined} />}
      </div>
    </div>
  );
}

/** 看着的那一条：说明、谁记的、能做什么、原话、正文。 */
function NoteView(props: { book: string; place: Place; fors: BookView["fors"]; item: Item; rev: string; edit: boolean; off: boolean; names: string[]; onShow: (name: string) => void; onBack?: () => void }) {
  const { place, item, off } = props;
  const [got, setGot] = useState<{ note?: string; error?: string } | null>(null);
  const live = link.value.phase === "live";
  useEffect(() => {
    if (!live) return;
    let mine = true;
    call("memory.read", { key: place.key, name: item.name }).then(
      (note) => mine && setGot({ note: JSON.stringify(note) }),
      (err) => mine && setGot({ error: reason(err) }),
    );
    return () => void (mine = false);
  }, [place.key, item.name, props.rev, live]);
  const note = got?.note ? read<Note>(mem_note(got.note, props.book, ...now())) : null;
  /** 看着被取代了的哪一份 */
  const [at, setAt] = useState("");
  const other = note?.others.find((one) => one.id === at);
  const shown = other ?? note;
  const settle = (take: boolean) =>
    attempt(async () => {
      const after = await call("memory.settle", { key: place.key, name: item.name, id: at, take });
      setGot({ note: JSON.stringify(after) });
      setAt("");
    });
  const drop = async () => {
    if (await confirm({ title: t("删除此版本？"), body: t("当前版本不受影响。"), action: t("删除"), danger: true })) await settle(false);
  };
  const act = (name: string, host = "") => () => void send("memory.change", { key: place.key, names: [item.name], act: name, host });
  const fit = props.fors.find((one) => one.machine === item.only);
  const remove = async () => {
    const ask = read<Ask>(mem_removal(item.about, item.sync ? withAlso() : ""));
    if (await confirm({ ...ask, danger: true })) act("remove")();
  };
  /** 正文里指着别的记忆的链接：换过去；别的相对地址打不开，网址在新标签页开（链接自己带着） */
  const follow = (event: MouseEvent) => {
    const href = (event.target as Element).closest?.("a[href]")?.getAttribute("href") ?? "";
    if (!href || /^[a-z][a-z0-9+.-]*:/i.test(href)) return;
    event.preventDefault();
    const name = href.replace(/^\.\//, "").replace(/[#?].*$/, "").replace(/\.md$/, "");
    if (props.names.includes(name)) props.onShow(name);
  };
  return (
    <div class="mem-note ly-sheet">
      <h4>
        {props.onBack && (
          <button class="ib" title={t("返回")} onClick={props.onBack}>
            <Icon name="left" />
          </button>
        )}
        <span>{shown?.about ?? item.about}</span>
      </h4>
      {note && (
        <p class="mem-meta">
          <span>{note.kind}</span>
          <Who by={note.by} />
          {item.host && <span title={t("写入此记忆的主机")}>{item.host}</span>}
          <span>{note.when}</span>
          <code>{note.file}</code>
          {fit && (
            <span class="mem-fit">
              {t("适用主机")}
              <Drop label={t("适用主机")} text={fit.label} disabled={off || !props.edit} items={() => props.fors.map((one): MenuEntry => ({ text: one.label, on: one === fit, run: act("only", one.machine) }))} />
            </span>
          )}
        </p>
      )}
      <div class="mem-acts" hidden={!!other}>
        {props.edit && (
          <Btn disabled={off || !note} onClick={() => note && (dialog.value = { kind: "edit", key: place.key, note, done: props.onShow })}>
            {t("编辑")}
          </Btn>
        )}
        {props.edit && (
          <Btn disabled={off} onClick={act(item.archived ? "restore" : "archive")}>
            {item.archived ? t("取消归档|记忆") : t("归档")}
          </Btn>
        )}
        <Btn disabled={off} onClick={() => void remove()}>
          {t("删除")}
        </Btn>
        {props.edit && !item.archived && <MoreButton disabled={off} items={() => [{ text: item.pinned ? t("取消置顶") : t("置顶"), run: act(item.pinned ? "unpin" : "pin") }]} />}
      </div>
      {note && note.others.length > 0 && !other && (
        <Strip icon="warn" tone="warn">
          <span>{note.replaced}</span>
          <Btn onClick={() => setAt(note.others[0].id)}>{t("查看")}</Btn>
        </Strip>
      )}
      {other && (
        <Strip icon="info">
          <span>{other.title}</span>
          {props.edit && (
            <Btn disabled={off} onClick={() => void settle(true)}>
              {t("恢复此版本")}
            </Btn>
          )}
          <Btn disabled={off} onClick={() => void drop()}>
            {t("删除")}
          </Btn>
          <Btn onClick={() => setAt("")}>{t("返回当前版本")}</Btn>
        </Strip>
      )}
      {note?.tied && !other && (
        <Strip icon="info">
          <span>{note.tied}</span>
          {props.edit && (
            <Btn disabled={off} onClick={act("only", note.tie_to)}>
              {note.tie}
            </Btn>
          )}
        </Strip>
      )}
      {got?.error && <p class="mem-said bad">{got.error}</p>}
      {!got && <p class="mem-said">{live ? t("正在读取…") : t("主机未连接")}</p>}
      {shown?.quote && (
        <blockquote>
          <small>{t("原话")}</small>
          {shown.quote}
        </blockquote>
      )}
      {shown && (
        <div class="mem-text" onClick={follow}>
          <Markdown text={shown.text} class="sm" />
        </div>
      )}
    </div>
  );
}

function OnePage(props: { project: string; off: boolean }) {
  const { off } = props;
  const [key, on = ""] = props.project.split("@");
  const at = { key, on };
  const book = useBook(at);
  const adding = useRef<() => void>(() => undefined);
  const view = book.raw ? bookView(book.raw) : null;
  const name = view?.project.name ?? placeIn(on ? there(on).desk.raw : raw.value, key)?.name ?? t("记忆");
  return (
    <div class="pf-page mem">
      <PageHead title={name} note={view?.note} onBack={() => go(HOME)}>
        {view?.last && <Cell class="mem-last">{view.last}</Cell>}
        {view?.edit && (
          <Aside disabled={off || view.busy || !view.project.tidy} onClick={() => tidyBook(book.raw)}>
            {mem_tidy_label()}
          </Aside>
        )}
        {view?.edit && <CreateButton text={t("新建…")} disabled={off} onClick={() => adding.current()} />}
        {view && <MoreButton disabled={off} items={() => moreItems(book.raw)} />}
      </PageHead>
      <div class="mem-wrap">
        <Pane at={at} book={book} adding={adding} />
      </div>
    </div>
  );
}

// ---------- 对话框 ----------

/** 下面一排：「取消」和主按钮。 */
function Foot(props: { busy: boolean; label: string; disabled?: boolean; onSend: () => void; children?: ComponentChildren }) {
  return (
    <div class="dbtns">
      {props.children}
      <Cancel disabled={props.busy} />
      <button class="btn pri" disabled={props.busy || props.disabled} onClick={props.onSend}>
        {props.busy && <i class="spin" />}
        {props.label}
      </button>
    </div>
  );
}

/** 开总开关：使用范围，导不导入 Claude Code 已有的。选了「仅所选项目」的接着选。 */
function OnDialog(props: { onClose: () => void }) {
  const { onClose } = props;
  const [view] = useState(() => read<{ title: string; lead: string; ranges: Way[]; import: string; import_on: string; import_off: string; action: string }>(mem_turning_on(raw.value)));
  const [range, setRange] = useState(view.ranges[0].code);
  const [take, setTake] = useState(true);
  const [busy, setBusy] = useState(false);
  const [bad, setBad] = useState("");
  const run = async () => {
    setBusy(true);
    setBad("");
    try {
      accept(await call("memory.switch", { on: true, range, take: take && view.import ? "copy" : "none" }));
      if (range === "picked") dialog.value = { kind: "names" };
      else onClose();
    } catch (err) {
      setBad(reason(err));
      setBusy(false);
    }
  };
  return (
    <Dialog title={view.title} onClose={onClose} width={480} closable={!busy} class="mdlg mem-dlg">
      <p class="mem-said">{view.lead}</p>
      <Ways name="mem-range" list={view.ranges} now={range} disabled={busy} onPick={setRange} />
      {view.import && <Check label={view.import} note={take ? view.import_on : view.import_off} on={take} onChange={setTake} />}
      {bad && <p class="dbad">{bad}</p>}
      <Foot busy={busy} label={view.action} onSend={() => void run()} />
    </Dialog>
  );
}

/** 使用范围的名单：勾了就存。 */
function NamesDialog(props: { onClose: () => void }) {
  const host = core();
  // 各台上的一起列
  const [shelf, setShelf] = useState("");
  const turn = host?.sync_turn() ?? 0;
  useEffect(() => {
    call("memory.list", { on: "*" }).then((got) => setShelf(JSON.stringify(got)), (err) => fail(reason(err)));
  }, [turn]);
  // 点了、主机还没回的：接着点的照它算
  const [now, setNow] = useState<string[] | null>(null);
  const latest = useRef(now);
  latest.current = now;
  if (!host || !shelf) return null;
  const { all } = read<Home>(mem_home(shelf, ""));
  const put = async (list: string[]) => {
    setNow(list);
    if (await send("memory.switch", { list })) setShelf(JSON.stringify(await call("memory.list", { on: "*" })));
    if (latest.current === list) setNow(null);
  };
  return (
    <ItemDialog
      title={all ? t("排除项目") : t("选择项目")}
      offer={read<PickOffer>(host.pick_memories(shelf))}
      chosen={now ?? read<string[]>(mem_chosen(shelf))}
      onChange={(list) => void put(list)}
      onClose={props.onClose}
    />
  );
}

/** 与其他项目共用：几台主机上的，选好才存。 */
function ShareDialog(props: { project: string; onClose: () => void }) {
  const { project, onClose } = props;
  const [got, setGot] = useState("");
  const [on, setOn] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [bad, setBad] = useState("");
  const view = useMemo(() => (got ? read<{ title: string; items: PickItem[]; groups: PickOffer["tabs"]; on: string[] }>(mem_peers(got)) : null), [got]);
  useEffect(() => {
    call("memory.peers", { key: project }).then(
      (peers) => {
        const text = JSON.stringify(peers);
        setGot(text);
        setOn(read<{ on: string[] }>(mem_peers(text)).on);
      },
      (err) => setBad(reason(err)),
    );
  }, [project]);
  const changed = view !== null && (view.on.length !== on.length || view.on.some((one) => !on.includes(one)));
  const run = async () => {
    setBusy(true);
    setBad("");
    try {
      await call("memory.share", read<object>(mem_share(got, on)));
      void loadMemory();
      onClose();
    } catch (err) {
      setBad(reason(err));
      setBusy(false);
    }
  };
  return (
    <Dialog title={view?.title ?? t("与其他项目共用")} onClose={onClose} width={500} closable={!busy} changed={changed} class="mdlg mem-dlg">
      {!view && !bad && <p class="mem-said">{t("正在读取…")}</p>}
      {view && view.items.length === 0 && <p class="mem-said">{t("没有其他项目")}</p>}
      {view && view.items.length > 0 && <ItemPick offer={{ tabs: view.groups, items: view.items }} by={t("主机")} chosen={on} onChange={setOn} />}
      {view && view.items.length > 0 && <p class="mem-said">{mem_sharing(got, on)}</p>}
      {bad && <p class="dbad">{bad}</p>}
      <Foot busy={busy} label={t("保存")} disabled={!changed} onSend={() => void run()} />
    </Dialog>
  );
}

function TidyDialog(props: { place: Place; from?: From; onClose: () => void }) {
  const { place, from, onClose } = props;
  const view = read<{ title: string; lead: string; scopes: Way[] }>(mem_tidying(JSON.stringify(place), from?.title));
  const [scope, setScope] = useState(view.scopes[0]?.code ?? "new");
  const [busy, setBusy] = useState(false);
  const [bad, setBad] = useState("");
  const run = async () => {
    setBusy(true);
    setBad("");
    try {
      const shelf = await call<RawShelf>("memory.tidy", { key: place.key, scope: scope === "session" && from ? { session: from.id } : scope });
      accept(shelf);
      // 接着看进度
      dialog.value = { kind: "result", key: place.key, since: shelf.run?.since };
    } catch (err) {
      setBad(reason(err));
      setBusy(false);
    }
  };
  return (
    <Dialog title={view.title} onClose={onClose} width={480} closable={!busy} class="mdlg mem-dlg">
      {view.lead && <p>{view.lead}</p>}
      {view.scopes.length > 0 && <Ways name="mem-scope" list={view.scopes} now={scope} disabled={busy} onPick={setScope} />}
      <div class="mem-model">
        <span>{t("使用的模型")}</span>
        <Writer off={busy} />
      </div>
      <Slow />
      {bad && <p class="dbad">{bad}</p>}
      <Foot busy={busy} label={t("开始整理|记忆")} onSend={() => void run()} />
    </Dialog>
  );
}

/** 整理的一批：看哪几个会话，做到哪了；点开是会话和写出的改动。 */
function PartRow(props: { part: Part; open: boolean; onFlip: () => void }) {
  const { part, open } = props;
  return (
    <div class={`mem-step mem-part ${part.state}`}>
      <div>
        <button type="button" aria-expanded={open} onClick={props.onFlip}>
          <Icon name={open ? "down" : "right"} />
          <span>{part.name}</span>
        </button>
        <small>{part.said}</small>
        {part.state === "done" ? <Icon name="circleCheck" /> : <i class={part.state === "run" ? "spin sm" : "mem-dot"} />}
      </div>
      {open && (
        <div class="mem-in">
          {part.talks.length > 0 && (
            <div class="mem-talks">
              {part.talks.map((talk, at) => (
                <span key={at}>
                  <Icon name="chat" />
                  <span>{talk.title}</span>
                  <small>{talk.note}</small>
                </span>
              ))}
            </div>
          )}
          {part.ops.map((op, at) => (
            <p key={at} class="mem-op">
              <i>{op.tag}</i>
              <span>{op.about}</span>
            </p>
          ))}
          {part.none && <p class="mem-said">{part.none}</p>}
        </div>
      )}
    </div>
  );
}

/** 在做的写做到哪了，做完了换成结果。`since`：看着它做的那一次什么时候开始的；直接来看结果的没有。 */
function ResultDialog(props: { project: string; since?: number; onClose: () => void }) {
  const book = useBook({ key: props.project });
  const since = useRef(props.since ?? 0);
  const [got, setGot] = useState("");
  const [open, setOpen] = useState<number[]>([]);
  /** 进度里点开、收起过的几批；没点过的只开着正在做的 */
  const [flips, setFlips] = useState<Record<number, boolean>>({});
  /** 点了取消：什么都没存下的就关上 */
  const [stopping, setStopping] = useState(false);
  const [busy, setBusy] = useState(false);
  const [bad, setBad] = useState("");
  const off = link.value.phase !== "live";
  const run = got ? null : runOf(book.raw);
  useTicking(!!run);
  if (run) since.current = run.since;
  const going = !!run;
  const ask = async (method: string, params: object) => {
    setBusy(true);
    setBad("");
    try {
      setGot(JSON.stringify(await call(method, { key: props.project, ...params })));
    } catch (err) {
      setBad(reason(err));
    }
    setBusy(false);
  };
  useEffect(() => {
    if (book.raw && !going && !got) void ask("memory.tidied", {});
  }, [!!book.raw, going]);
  const trouble = (since.current && book.raw && bookPlace(book.raw).trouble) || "";
  const view = got ? read<Tidied>(mem_tidied(got, since.current, trouble)) : null;
  // 取消的、没存下什么的：页上写着，不用再看
  const nothing = stopping && view?.steps.length === 0;
  useEffect(() => void (nothing && props.onClose()), [nothing]);
  const undo = (steps: number[], accept: boolean) => void ask("memory.undo", { steps, accept });
  if (run) {
    const stop = () => {
      setStopping(true);
      cancel();
    };
    return (
      <Dialog title={run.title} onClose={props.onClose} width={680} class="mdlg mem-dlg">
        <p class="mem-said mem-run">{run.about}</p>
        <div class="mem-steps">
          {run.parts.map((part, at) => {
            const on = flips[at] ?? part.state === "run";
            return <PartRow key={at} part={part} open={on} onFlip={() => setFlips({ ...flips, [at]: !on })} />;
          })}
        </div>
        <div class="dbtns">
          <button class="btn ghost mem-left" disabled={off || stopping} onClick={stop}>
            {stopping ? t("正在取消…") : t("取消整理")}
          </button>
          <button class="btn pri" onClick={props.onClose}>
            {t("在后台继续")}
          </button>
        </div>
      </Dialog>
    );
  }
  const failed = bad || (view ? "" : book.error);
  return (
    <Dialog title={view?.title ?? (since.current ? t("正在整理…") : t("整理结果"))} onClose={props.onClose} width={680} class="mdlg mem-dlg">
      <div class="mem-steps">
        {!view && !failed && <p class="mem-said">{t("正在读取…")}</p>}
        {view?.trouble && <p class="mem-line">{view.trouble}</p>}
        {view?.line && <p class="mem-line">{view.line}</p>}
        {view?.left && <p class="mem-said">{view.left}</p>}
        {view?.steps.map((step) => {
          const on = open.includes(step.at);
          return (
            <div key={step.at} class="mem-step">
              <div>
                <button type="button" aria-expanded={on} onClick={() => setOpen(on ? open.filter((one) => one !== step.at) : [...open, step.at])}>
                  <Icon name={on ? "down" : "right"} />
                  <i>{step.tag}</i>
                  <span>
                    {step.about}
                    {step.was && <s>{step.was}</s>}
                    {step.why && <small>{step.why}</small>}
                  </span>
                </button>
                {step.state && <small>{step.state}</small>}
                {step.undo && (
                  <Btn disabled={busy} onClick={() => undo([step.at], false)}>
                    {t("撤销")}
                  </Btn>
                )}
                {step.accept && (
                  <Btn disabled={busy} onClick={() => undo([step.at], true)}>
                    {t("采用")}
                  </Btn>
                )}
              </div>
              {on && <DiffFile file={step.view} />}
            </div>
          );
        })}
      </div>
      {failed && <p class="dbad">{failed}</p>}
      <div class="dbtns">
        <button class="btn ghost mem-left" disabled={busy || !view?.undo} onClick={() => undo([], false)}>
          {t("全部撤销")}
        </button>
        <button class={view?.again ? "btn" : "btn pri"} onClick={props.onClose}>
          {view?.again ? t("关闭") : t("完成")}
        </button>
        {view?.again && (
          <button class="btn pri" disabled={off} onClick={() => tidyBook(book.raw)}>
            {view.again}
          </button>
        )}
      </div>
    </Dialog>
  );
}

const draftOf = (note: Note): Draft => ({ name: note.name, rev: note.rev, about: note.about, code: note.code, text: note.text });

/** 新建、编辑一条。主机上的已经变了：不盖，写着的留着，由人选重新载入还是覆盖。 */
function EditDialog(props: { project: string; note?: Note; onDone: (name: string) => void; onClose: () => void }) {
  const { project } = props;
  const [first, setFirst] = useState<Draft>(props.note ? draftOf(props.note) : { name: "", rev: "", about: "", code: "project", text: "" });
  const [draft, setDraft] = useState(first);
  const [busy, setBusy] = useState(false);
  const [clash, setClash] = useState(false);
  const [bad, setBad] = useState("");
  const changed = JSON.stringify(draft) !== JSON.stringify(first);
  const put = (part: Partial<Draft>) => setDraft((old) => ({ ...old, ...part }));
  const save = async (rev = draft.rev) => {
    if (busy) return;
    setBusy(true);
    setBad("");
    setClash(false);
    try {
      const note = await call<{ name: string }>("memory.save", read<object>(mem_save(project, JSON.stringify({ ...draft, rev }))));
      props.onClose();
      props.onDone(note.name);
    } catch (err) {
      setClash(first.name !== "" && err instanceof ApiError && err.code === "conflict");
      setBad(reason(err));
      setBusy(false);
    }
  };
  /** 主机上现在的那一条 */
  const latest = async (use: (note: Note) => void) => {
    try {
      use(read<Note>(mem_note(JSON.stringify(await call("memory.read", { key: project, name: first.name })), "", ...now())));
    } catch (err) {
      setBad(reason(err));
    }
  };
  const reload = () =>
    latest((note) => {
      setFirst(draftOf(note));
      setDraft(draftOf(note));
      setClash(false);
      setBad("");
    });
  const kinds = read<{ code: string; label: string }[]>(mem_kinds());
  return (
    <Dialog title={first.name ? t("编辑记忆") : t("新建记忆")} onClose={props.onClose} width={640} closable={!busy} changed={changed} class="mdlg mem-dlg">
      <FormLine label={t("说明")}>
        <input class="field" ref={autofocus} aria-label={t("说明")} placeholder={t("一句话，显示在索引中")} value={draft.about} disabled={busy} onInput={(event) => put({ about: event.currentTarget.value })} />
      </FormLine>
      <FormLine label={t("分类")}>
        <Drop label={t("分类")} text={kinds.find((one) => one.code === draft.code)?.label ?? ""} disabled={busy} items={() => kinds.map((one): MenuEntry => ({ text: one.label, on: one.code === draft.code, run: () => put({ code: one.code }) }))} />
      </FormLine>
      <FormLine label={t("内容|记忆")}>
        <textarea class="field mem-area" aria-label={t("内容|记忆")} value={draft.text} disabled={busy} onInput={(event) => put({ text: event.currentTarget.value })} />
      </FormLine>
      {bad && <p class="dbad">{bad}</p>}
      {clash && (
        <p class="mem-clash">
          <Btn onClick={() => void reload()}>{t("重新载入")}</Btn>
          <Btn onClick={() => void latest((note) => void save(note.rev))}>{t("覆盖保存")}</Btn>
        </p>
      )}
      <Foot busy={busy} label={t("保存")} disabled={!changed || !mem_ready(JSON.stringify(draft))} onSend={() => void save()} />
    </Dialog>
  );
}

/** 开着的对话框：管理页、会话页都用，挂在外壳上；去了别的页收掉。 */
export function MemoryDialogs() {
  const now = dialog.value;
  const close = () => (dialog.value = null);
  const { page } = route.value;
  useEffect(() => close, [page]);
  switch (now?.kind) {
    case "on":
      return <OnDialog onClose={close} />;
    case "names":
      return <NamesDialog onClose={close} />;
    case "share":
      return <ShareDialog project={now.key} onClose={close} />;
    case "tidy":
      return <TidyDialog place={now.place} from={now.from} onClose={close} />;
    case "result":
      return <ResultDialog key={`${now.key} ${now.since ?? ""}`} project={now.key} since={now.since} onClose={close} />;
    case "edit":
      return <EditDialog project={now.key} note={now.note} onDone={now.done} onClose={close} />;
    default:
      return null;
  }
}

export function MemorySection(props: { project?: string }) {
  // 删除时写别的主机跟不跟着删
  useSync();
  void lang.value;
  void tick.value;
  const live = link.value.phase === "live";
  // 回到这一页、重连上、记忆变了：再读一遍
  const turn = core()?.sync_turn() ?? 0;
  useEffect(() => {
    void loadMemory();
  }, [live, generation.value, turn]);
  // 旧版主机没有这一页（换过来的、收藏的网址）
  const none = live && !can("memory");
  useEffect(() => {
    if (none) go("/settings", true);
  }, [none]);
  return props.project ? <OnePage key={props.project} project={props.project} off={!live} /> : <ListPage off={!live} />;
}
