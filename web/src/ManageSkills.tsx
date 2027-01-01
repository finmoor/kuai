// 管理此主机 → 技能（同电脑版 fr-app/src/skill_page.rs）：内容只有一份，各程序目录里是指向它的链接。清单（按来源分组、各程序
// 自有的）、单个技能、添加三页，看内容、看更改、更新、接管、停止管理、确认的对话框。写什么字、点了是什么都由核心定（`fr_front::skills`），这里只画、只调接口。
import { signal } from "@preact/signals";
import type { ComponentChildren } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import { ByHost, type Desk, type Host, useHosts } from "./byHost";
import type { FileView } from "./chat-types";
import {
  skill_adding,
  skill_adopting,
  skill_allow,
  skill_dropping,
  skill_found,
  skill_linked,
  skill_mending,
  skill_one,
  skill_page,
  skill_releasing,
  skill_removal,
  skill_side,
  skill_sources,
  skill_there,
  skill_text,
  skill_touched,
  skill_typed,
  skill_updating,
  source_skill,
} from "./core/fr_web";
import { Markdown } from "./ChatRows";
import { DirBrowser } from "./DirBrowser";
import { lang, t, tf } from "./i18n";
import { Icon, type Mark, ProgramIcon, Tile } from "./icons";
import { Cell, CreateButton, FilterField, MoreButton, Strip } from "./lay";
import { PCheck } from "./ManagePresets";
import { DiffFile } from "./PluginBlocks";
import { Aside, Btn, Card, Line, List, ListRow, Name, Nothing, PrefPage, Section } from "./prefs";
import { Shelf, type ShelfNow, type ShelfRow } from "./shelf";
import { openDir } from "./openPath";
import { call, can, core, generation, go, link, switchHost, tick } from "./state";
import { useSync, withAlso } from "./sync";
import { autofocus, Cancel, Check, confirm, Dialog, fail, menu, type MenuEntry, reason, Switch } from "./ui";
import "./manageMcp.css";
import "./manageSkills.css";

// 下面几样同核心 `fr_front::skills` 里的（去掉名字前面的 Skill）
type Act = "none" | "allow" | "update" | "changes" | "mend";
interface Seat {
  id: string;
  name: string;
  logo: string;
  look: "on" | "off" | "shared" | "blocked" | "fixed" | "lost" | "absent";
  on: boolean;
  note: string;
  tip: string;
}
interface Row {
  name: string;
  mark: Mark;
  about: string;
  from: string;
  tags: string[];
  /** 「处理…」说的是哪家 */
  program: string;
  asked: boolean;
  state: string;
  warn: boolean;
  act: Act;
  label: string;
  seats: Seat[];
}
interface Group {
  id: string;
  title: string;
  at: string;
  icon: "folder" | "branch";
  rows: Row[];
  note: string;
  joins: boolean;
  auto: boolean;
  /** `note` 是「1/2」：只开了几个 */
  seats: Seat[];
}
interface Own {
  paths: string[];
  name: string;
  mark: Mark;
  about: string;
  count: number;
  at: string;
  dead: boolean;
  seats: { name: string; logo: string; on: boolean }[];
  by: string;
  adopt: string;
  drop: string;
}
interface Way {
  stay: boolean;
  title: string;
  note: string;
}
interface Adopt {
  title: string;
  at: string;
  picks: { path: string; name: string; about: string }[];
  ways: Way[];
  auto: string;
  action: string;
}
interface Mend {
  title: string;
  body: string;
  leave: string;
  back: string;
}
interface Release {
  title: string;
  body: string;
  keep: string;
  action: string;
  names: string[];
}
interface Page {
  rows: Row[];
  groups: Group[];
  own: Own[];
  own_count: number;
  cost: string;
}
interface One {
  row: Row;
  site: string;
  version: string;
  changed: string[];
  strips: string[];
  update: string;
  removable: boolean;
  updatable: boolean;
}
interface Ask {
  title: string;
  body: string;
  action: string;
}
interface Allow {
  name: string;
  title: string;
  from: string;
  about: string;
  digest: string;
}
interface Finding {
  risk: string;
  at: string;
  file: string;
  text: string;
}
interface Text {
  text: string;
  markdown: boolean;
  files: string[];
  findings: Finding[];
  warn: string;
  note: string;
  more: number;
}
interface Touched {
  file: string;
  edits: { place: string; view: FileView; note: string }[];
}
interface Update {
  title: string;
  lead: string;
  findings: Finding[];
  warn: string;
  note: string;
  action: string;
  anyway: boolean;
}
interface Found {
  name: string;
  mark: Mark;
  about: string;
  size: string;
  bad: string;
  warn: string;
  findings: Finding[];
}
interface Pick {
  list: Found[];
  action: string;
  anyway: boolean;
  note: string;
}

// ---------- 主机上的 ----------

/** 主机回的那一份（原样的 JSON）；没读到过是空的，读到之前留着上次的 */
const raw = signal("");
/** 没读到的原因 */
const error = signal("");
/** 正在问有没有新版 */
const checking = signal(false);
/** 正在更新哪几个 */
const updating = signal<string[]>([]);
/** 开着的对话框 */
type Open =
  | { kind: "text"; title: string; ask: object; file: string }
  | { kind: "changes"; name: string }
  | { kind: "allow"; name: string }
  | { kind: "mend"; name: string; program: string }
  | { kind: "own"; own: Own; desk: Desk }
  | { kind: "adopt"; own: Own; desk: Desk }
  | { kind: "release"; source: string }
  | { kind: "update"; name: string; changed: string[]; findings: string }
  | null;
const dialog = signal<Open>(null);

const read = <T,>(text: string) => JSON.parse(text) as T;

function take(shelf: unknown): void {
  raw.value = JSON.stringify(shelf);
  error.value = "";
}

export function loadSkills(): Promise<void> {
  if (link.value.phase !== "live" || !can("skill_lib")) return Promise.resolve();
  return call("skills.list").then(take, (err) => void (error.value = reason(err)));
}

/** 主机回的那一份；没读到过是空的。 */
export const skillShelf = (): string => raw.value;

/** 看着的这台上的 */
const here: Desk = {
  get raw() {
    return raw.value;
  },
  call,
  take,
  load: loadSkills,
};

/** 左栏写的：几个、要人处理的（写在点上）。 */
export function skillSide(): { count: number; need: string } | null {
  void lang.value;
  return raw.value ? read(skill_side(raw.value)) : null;
}

/** 让主机做一个改动，回的是改完以后的整份；没成的说原因，再读一遍。 */
async function change(method: string, params: object, desk = here): Promise<boolean> {
  try {
    desk.take(await desk.call(method, params));
    return true;
  } catch (err) {
    fail(reason(err));
    void desk.load();
    return false;
  }
}

// ---------- 点了做什么 ----------

const HOME = "/manage/skills";
const pageOf = (name: string) => `${HOME}/s/${encodeURIComponent(name)}`;

const oneOf = (name: string) => (raw.value ? read<One | null>(skill_one(raw.value, name)) : null);

/** 有没有新版：`names` 空着是全部。 */
async function check(names: string[]): Promise<void> {
  if (checking.value) return;
  checking.value = true;
  await change("skills.check", { names });
  checking.value = false;
}

/** 点不动的：没装，内容就在它的目录里。 */
const stuck = (seat: Seat) => seat.look === "absent" || seat.look === "fixed";

/** 点了一家的图标、开关；链接被人动过的先问怎么办。 */
function flip(name: string, seat: Seat): void {
  if (seat.look === "lost") dialog.value = { kind: "mend", name, program: seat.id };
  else void change("skills.switch", { name, program: seat.id, on: !seat.on });
}

/** 整组开、关一家：有没开的先都开。 */
async function flipAll(group: Group, seat: Seat, desk = here): Promise<void> {
  const on = !seat.on || seat.note !== "";
  for (const row of group.rows) {
    const one = row.seats.find((it) => it.id === seat.id);
    if (!one || one.on === on || stuck(one)) continue;
    if (!(await change("skills.switch", { name: row.name, program: seat.id, on }, desk))) return;
  }
}

/** 来源里新增的技能自动加入、不再自动加入。 */
async function joins(group: Group): Promise<void> {
  await call("source.set", { url: group.id, auto: !group.auto }).catch((err) => fail(reason(err)));
  void loadSkills();
}

/** 看过了：不再标「新增」。 */
function seen(): void {
  if (!raw.value || link.value.phase !== "live") return;
  type Raw = { skills: { skill: { name: string; fresh?: boolean } }[] };
  const names = read<Raw>(raw.value).skills.filter((row) => row.skill.fresh);
  if (names.length > 0) void call("skills.seen", { names: names.map((row) => row.skill.name) }).then(take, () => undefined);
}

async function remove(name: string): Promise<void> {
  const ask = read<Ask | null>(skill_removal(raw.value, name, withAlso()));
  // 删掉以后那一页自己回到清单
  if (ask && (await confirm({ ...ask, danger: true }))) await change("skills.remove", { name });
}

/** 去掉各程序自有的一行；链接失效的不用问。 */
async function drop(own: Own, desk: Desk): Promise<void> {
  const ask = own.dead ? null : read<Ask | null>(skill_dropping(desk.raw, own.paths));
  if (own.dead || (ask && (await confirm({ ...ask, danger: true })))) await change("skills.drop", { paths: own.paths }, desk);
}

/** 有新版的都更新。要问的留到最后，先问头一个，其余的在各自那一行上点。 */
async function updateAll(names: string[]): Promise<void> {
  const mine = left;
  const asks = names.filter((name) => (oneOf(name)?.changed.length ?? 0) > 0);
  for (const name of names.filter((name) => !asks.includes(name))) await update(name);
  if (asks[0] && !dialog.value && mine === left) await update(asks[0]);
}

/** 更新一个。改过的先选哪些换成新的；没改过的直接更新，有要留意的几处再问。 */
async function update(name: string): Promise<void> {
  if (updating.value.includes(name)) return;
  const changed = oneOf(name)?.changed ?? [];
  if (changed.length > 0) return void (dialog.value = { kind: "update", name, changed, findings: "[]" });
  updating.value = [...updating.value, name];
  const mine = left;
  try {
    const got = await call<{ shelf: object; findings?: object[] }>("skills.update", { name });
    take(got.shelf);
    if (got.findings?.length && mine === left) dialog.value = { kind: "update", name, changed, findings: JSON.stringify(got.findings) };
  } catch (err) {
    fail(reason(err));
    void loadSkills();
  } finally {
    updating.value = updating.value.filter((one) => one !== name);
  }
}

/** 离开这一页几次了：等到一半走开的不再弹窗口 */
let left = 0;

function act(row: Row): void {
  if (row.act === "allow" || row.act === "changes") dialog.value = { kind: row.act, name: row.name };
  else if (row.act === "mend") dialog.value = { kind: "mend", name: row.name, program: row.program };
  else if (row.act === "update") void update(row.name);
}

// ---------- 小件 ----------

/** 状态旁边的按钮。 */
function ActButton(props: { row: Row; off: boolean }) {
  const { row } = props;
  if (row.act === "none") return null;
  const busy = updating.value.includes(row.name);
  return (
    <Btn
      tone={row.act === "allow" ? "pri" : undefined}
      busy={busy}
      disabled={props.off || busy}
      onClick={(event) => {
        event.stopPropagation();
        act(row);
      }}
    >
      {row.label}
    </Btn>
  );
}

/** 各家程序的图标，点一下开、关。`all`：整组的，只开了几个的淡一些。 */
function Seats(props: { seats: Seat[]; off: boolean; all?: boolean; onFlip: (seat: Seat) => void }) {
  return (
    <span class="mcp-seats" onClick={(event) => event.stopPropagation()}>
      {props.seats.map((seat) => (
        <button
          key={seat.id}
          type="button"
          class={`${seat.look} ${props.all && seat.note ? "some" : ""}`}
          aria-pressed={seat.on}
          aria-label={seat.tip}
          title={seat.tip}
          disabled={props.off || stuck(seat)}
          onClick={() => props.onFlip(seat)}
        >
          <ProgramIcon icon={seat.logo} />
        </button>
      ))}
    </span>
  );
}

/** 一行里的名称、从哪来，下面是说明。 */
function Named(props: { name: string; tags?: string[]; from?: string; about: string }) {
  return (
    <span class="ly-words">
      <b>
        {props.name}
        {props.tags?.map((tag) => (
          <i key={tag} class="plg-chip">
            {tag}
          </i>
        ))}
        {props.from && (
          <small class="mcp-by" title={props.from}>
            {props.from}
          </small>
        )}
      </b>
      {props.about && <small title={props.about}>{props.about}</small>}
    </span>
  );
}

/** 要留意的几处：为什么、在哪（点了看那个文件）、那一行原文。 */
function Findings(props: { list: Finding[]; onOpen?: (file: string) => void }) {
  const { list, onOpen } = props;
  if (list.length === 0) return null;
  return (
    <div class="skl-finds">
      {list.map((one, at) => (
        <div key={at}>
          <span>
            <b>{one.risk}</b>
            {onOpen ? (
              <button type="button" onClick={() => onOpen(one.file)}>
                {one.at}
              </button>
            ) : (
              <i>{one.at}</i>
            )}
          </span>
          <code>{one.text}</code>
        </div>
      ))}
    </div>
  );
}

/** 看一个技能的内容：左边文件列表，右边正文。`ask` 是 `skills.read` 的参数，`file` 空着是正文。 */
function Reader(props: { ask: object; file: string; desk?: Desk; onFile: (file: string) => void; onText?: (text: Text) => void }) {
  const { file, onFile } = props;
  const [files, setFiles] = useState<string[]>([]);
  const [got, setGot] = useState<{ text?: Text; error?: string } | null>(null);
  const live = link.value.phase === "live";
  useEffect(() => {
    if (!live) return;
    let mine = true;
    setGot(null);
    (props.desk ?? here).call("skills.read", { ...props.ask, file }).then(
      (shown) => {
        if (!mine) return;
        const text = read<Text>(skill_text(file, JSON.stringify(shown)));
        setFiles(text.files);
        setGot({ text });
        props.onText?.(text);
      },
      (err) => mine && setGot({ error: reason(err) }),
    );
    return () => void (mine = false);
  }, [JSON.stringify(props.ask), file, live]);
  /** 正文里的链接：指着这个技能里的文件的在这里看，网址在新标签页开（链接自己带着） */
  const follow = (event: MouseEvent) => {
    const anchor = (event.target as HTMLElement).closest("a");
    const href = anchor?.getAttribute("href") ?? "";
    if (!anchor || /^[a-z][a-z0-9+.-]*:|^\/\//i.test(href)) return;
    event.preventDefault();
    const path = skill_linked(files, file, href);
    if (path) onFile(path);
  };
  const text = got?.text;
  return (
    <div class="skl-read">
      {files.length > 1 && (
        <div class="skl-files" role="tablist" aria-label={t("文件")}>
          {files.map((one) => (
            <button key={one} type="button" role="tab" aria-selected={one === (file || "SKILL.md")} title={one} onClick={() => onFile(one)}>
              <bdi>{one}</bdi>
            </button>
          ))}
        </div>
      )}
      <div class="skl-text" onClick={follow}>
        {!got && <p class="skl-said">{live ? t("正在读取…") : t("主机未连接")}</p>}
        {got?.error && <p class="skl-said bad">{got.error}</p>}
        {text && (text.markdown ? <Markdown text={text.text} class="sm" /> : <pre>{text.text}</pre>)}
        {text && text.more > 0 && <p class="skl-said">{tf("{n} 行未显示", { n: text.more })}</p>}
      </div>
    </div>
  );
}

/** 一个文件在各处改了什么。 */
function Edits(props: { one: Touched }) {
  return (
    <>
      {props.one.edits.map((edit, at) => (
        <div key={at} class="skl-edit">
          {edit.place && <small>{edit.place}</small>}
          <DiffFile file={edit.view} />
          {edit.note && <small>{edit.note}</small>}
        </div>
      ))}
    </>
  );
}

/** 本地改过的，按文件合起来：没读到的是原因，还在读的是 null。 */
function useTouched(name: string, changed: string[]): { files?: Touched[]; error?: string } | null {
  const [got, setGot] = useState<{ files?: Touched[]; error?: string } | null>(changed.length === 0 ? { files: [] } : null);
  useEffect(() => {
    if (changed.length === 0) return;
    let mine = true;
    const ask = async (place: string) => ({ place, changes: await call("skills.diff", { name, dir: place }) });
    Promise.all(changed.map(ask)).then(
      (places) => mine && setGot({ files: read(skill_touched(JSON.stringify(places))) }),
      (err) => mine && setGot({ error: reason(err) }),
    );
    return () => void (mine = false);
  }, []);
  return got;
}

const waiting = () => error.value || (link.value.phase === "live" ? t("正在读取…") : t("主机未连接"));

// ---------- 清单 ----------

/** 清单的一行；`inside`：在来源的那一组里，不再写从哪来。 */
/** 点开一个：别的主机上的换到那台看。 */
const openOne = (name: string, host?: Host) => (host ? void switchHost(host.chain, host.name, pageOf(name)) : go(pageOf(name)));

/** `host`：别的主机上的，只能开关，别的点开到那台上做。 */
function SkillLine(props: { row: Row; off: boolean; inside?: boolean; host?: Host }) {
  const { row, off, host } = props;
  const turn = (seat: Seat) => (host && seat.look !== "lost" ? void change("skills.switch", { name: row.name, program: seat.id, on: !seat.on }, host.desk!) : host ? openOne(row.name, host) : flip(row.name, seat));
  return (
    <ListRow class="mcp-row" onClick={() => openOne(row.name, host)}>
      <Tile mark={row.mark} />
      <Named name={row.name} tags={row.tags} from={props.inside ? "" : row.from} about={row.about} />
      {row.state && (
        <Cell tone={row.warn ? "warn" : undefined} class="mcp-st">
          <span title={row.state}>{row.state}</span>
        </Cell>
      )}
      {!host && <ActButton row={row} off={off} />}
      {!row.asked && <Seats seats={row.seats} off={off} onFlip={turn} />}
    </ListRow>
  );
}

/** 从同一个来源加的几个：组头是来源，整组的菜单和开关。 */
function GroupPart(props: { group: Group; off: boolean; host?: Host }) {
  const { group, off, host } = props;
  const items = (): MenuEntry[] => {
    const release = read<Release | null>(skill_releasing(raw.value, group.id, ""));
    return [
      ...(group.joins ? [{ text: t("自动加入新增的技能"), on: group.auto, run: () => void joins(group) }, { sep: true as const }] : []),
      ...(group.at ? [{ text: t("在文件页中打开"), run: () => void openDir(group.at, true) }, { sep: true as const }] : []),
      ...(release ? [{ text: `${release.action}…`, danger: true, run: () => void (dialog.value = { kind: "release", source: group.id }) }] : []),
    ];
  };
  return (
    <section class="pf-sec">
      <div class="skl-gh">
        <Icon name={group.icon} />
        <span class="ly-words">
          <b>
            {group.title}
            <small class="mcp-by">{group.rows.length}</small>
          </b>
          {group.at && (
            <small class="mono" title={group.at}>
              {group.at}
            </small>
          )}
        </span>
        {group.note && <Cell>{group.note}</Cell>}
        {!host && <MoreButton disabled={off} items={items} />}
        <Seats seats={group.seats} off={off} all onFlip={(seat) => void flipAll(group, seat, host?.desk ?? here)} />
      </div>
      <List>
        {group.rows.map((row) => (
          <SkillLine key={row.name} row={row} off={off} inside host={host} />
        ))}
      </List>
    </section>
  );
}

/** 各程序自有的一行：一个，或者链接到同一个文件夹的几个。失效的只能移除。 */
function OwnLine(props: { own: Own; off: boolean; desk: Desk }) {
  const { own, off, desk } = props;
  const look = () => void (dialog.value = { kind: "own", own, desk });
  const items = (): MenuEntry[] => [
    { text: t("查看内容"), run: look },
    ...(own.drop ? [{ sep: true as const }, { text: own.drop, danger: true, run: () => void drop(own, desk) }] : []),
  ];
  return (
    <ListRow class="mcp-row" onClick={own.dead ? undefined : look}>
      {own.count > 0 ? (
        <span class="tile plain" aria-hidden="true">
          <Icon name="folder" class="line" />
        </span>
      ) : (
        <Tile mark={own.mark} />
      )}
      <span class="ly-words">
        <b>
          {own.name}
          {own.count > 0 && <small class="mcp-by">{tf("{n} 个技能", { n: own.count })}</small>}
        </b>
        {own.about && <small title={own.about}>{own.about}</small>}
        <small class={`mono ${own.dead ? "bad" : ""}`} title={own.at}>
          {own.at}
        </small>
      </span>
      {!own.dead && (
        <span class="mcp-seats still" title={own.by} role="img" aria-label={own.by}>
          {own.seats.map((seat) => (
            <i key={seat.name} class={seat.on ? "on" : "absent"}>
              <ProgramIcon icon={seat.logo} />
            </i>
          ))}
        </span>
      )}
      {(own.adopt || own.dead) && (
        <Btn
          disabled={off}
          onClick={(event) => {
            event.stopPropagation();
            if (own.dead) void drop(own, desk);
            else dialog.value = { kind: "adopt", own, desk };
          }}
        >
          {own.dead ? own.drop : own.adopt}
        </Btn>
      )}
      {!own.dead && (
        <span onClick={(event) => event.stopPropagation()}>
          <MoreButton disabled={off} items={items} />
        </span>
      )}
    </ListRow>
  );
}

function ListPage(props: { off: boolean }) {
  const { off } = props;
  const page = raw.value ? read<Page>(skill_page(raw.value)) : null;
  const hosts = useHosts("skills.list", "skill_lib", here);
  // 自动加入的看过一次就不再标「新增」
  useEffect(() => () => seen(), []);
  const newer = page ? [...page.rows, ...page.groups.flatMap((group) => group.rows)].filter((row) => row.act === "update").map((row) => row.name) : [];
  const side = (
    <>
      {newer.length > 1 && (
        <Aside busy={updating.value.length > 0} disabled={off || updating.value.length > 0} onClick={() => void updateAll(newer)}>
          {tf("全部更新 {n}", { n: newer.length })}
        </Aside>
      )}
      <Aside busy={checking.value} disabled={off || !page || checking.value} onClick={() => void check([])}>
        {t("检查更新")}
      </Aside>
      <CreateButton text={t("添加…")} disabled={off || !page} onClick={() => go(`${HOME}/add`)} />
    </>
  );
  const none = page?.rows.length === 0 && page.groups.length === 0;
  return (
    <PrefPage title={t("技能")} note={t("由 Kuai 放入各程序的技能目录")} side={side} back="/settings" wide class="mcp skl">
      {(!page || error.value || none || page.rows.length > 0) && (
        <Section>
          <List>
            {!page && <Nothing>{waiting()}</Nothing>}
            {page && error.value && <Nothing>{error.value}</Nothing>}
            {none && <Nothing>{t("暂无技能")}</Nothing>}
            {page?.rows.map((row) => <SkillLine key={row.name} row={row} off={off} />)}
          </List>
        </Section>
      )}
      {page?.groups.map((group) => <GroupPart key={group.id} group={group} off={off} />)}
      {hosts.map((host) => {
        if (host.me || !host.desk?.raw) return null;
        const there = read<Page>(skill_there(host.desk.raw, host.name));
        return (
          <div key={host.id}>
            {there.rows.length > 0 && (
              <Section>
                <List>
                  {there.rows.map((row) => (
                    <SkillLine key={row.name} row={row} off={off} host={host} />
                  ))}
                </List>
              </Section>
            )}
            {there.groups.map((group) => (
              <GroupPart key={group.id} group={group} off={off} host={host} />
            ))}
          </div>
        );
      })}
      <ByHost
        hosts={hosts}
        title={t("各程序自有")}
        note={t("照常生效，不受以上开关控制")}
        none={t("此主机上没有程序自有的技能")}
        part={(host) => {
          const desk = host ? host.desk : here;
          if (!desk?.raw) return null;
          const { own, own_count } = read<Page>(skill_page(desk.raw));
          return { count: own_count, rows: own.map((one) => <OwnLine key={one.paths[0]} own={one} off={off} desk={desk} />) };
        }}
      />
      {page?.cost && (
        <Section title={t("开始会话时占用")}>
          <p class="pf-lead">{page.cost}</p>
        </Section>
      )}
    </PrefPage>
  );
}

// ---------- 单个技能 ----------

function OnePage(props: { name: string; off: boolean }) {
  const { name, off } = props;
  const one = oneOf(name);
  const [file, setFile] = useState("");
  const gone = raw.value !== "" && one === null;
  useEffect(() => {
    if (gone) go(HOME, true);
  }, [gone]);
  if (gone) return null;
  if (!one) {
    return (
      <PrefPage title={t("技能")} onBack={() => go(HOME)}>
        <List>
          <Nothing>{waiting()}</Nothing>
        </List>
      </PrefPage>
    );
  }
  const { row } = one;
  const busy = updating.value.includes(name);
  const side = (
    <>
      {one.updatable && !row.asked && (
        <Aside busy={checking.value} disabled={off || checking.value || busy} onClick={() => void check([name])}>
          {t("检查更新")}
        </Aside>
      )}
      {one.update && (
        <button class="btn pri ly-create" disabled={off || busy} onClick={() => void update(name)}>
          {busy && <i class="spin" />}
          {one.update}
        </button>
      )}
      {one.removable && (
        <button class="ib" title={t("更多")} disabled={off} onClick={(event) => menu(event.currentTarget, [{ text: `${read<Ask>(skill_removal(raw.value, name, "")).action}…`, danger: true, run: () => void remove(name) }], { end: true, min: 140 })}>
          <Icon name="more" />
        </button>
      )}
    </>
  );
  return (
    <PrefPage title={row.name} side={side} onBack={() => go(HOME)} wide class="mcp skl">
      {one.strips.map((text) => (
        <div key={text} class="mcp-strip">
          <Strip icon={row.asked ? "shieldAlert" : "triangleAlert"} tone="warn">
            <span>{text}</span>
            {row.asked && <ActButton row={row} off={off} />}
          </Strip>
        </div>
      ))}
      {row.act === "mend" && (
        <div class="mcp-strip">
          <Strip icon="triangleAlert" tone="warn">
            <span>{row.state}</span>
            <ActButton row={row} off={off} />
          </Strip>
        </div>
      )}
      {row.about && <p class="pf-lead">{row.about}</p>}
      <Section>
        <Card>
          <Line title={t("来源")}>
            <code class="mcp-at">{row.from}</code>
            {one.site && (
              <a class="btn h24" href={one.site} target="_blank" rel="noreferrer">
                {t("打开项目网页")}
              </a>
            )}
          </Line>
          {one.version && (
            <Line title={t("版本")}>
              <code class="mcp-at">{one.version}</code>
            </Line>
          )}
          {one.changed.length > 0 && (
            <Line title={t("本地已修改")} note={<span class="skl-places">{one.changed.join("\n")}</span>}>
              <Btn disabled={off} onClick={() => (dialog.value = { kind: "changes", name })}>
                {t("查看更改")}
              </Btn>
            </Line>
          )}
        </Card>
      </Section>
      {!row.asked && (
        <Section title={t("由哪些程序使用")}>
          <Card>
            {row.seats.map((seat) => (
              <div key={seat.id} class="pf-line mcp-prog">
                <ProgramIcon icon={seat.logo} class={`agi ${seat.look}`} />
                <Name title={seat.name} note={seat.note} />
                <div class="pf-ctl">
                  <Switch small label={seat.name} on={seat.on} disabled={off || stuck(seat)} onChange={() => flip(name, seat)} />
                </div>
              </div>
            ))}
          </Card>
        </Section>
      )}
      <Section title={t("内容|技能")}>
        <Reader key={digestOf(name)} ask={{ name }} file={file} onFile={setFile} />
      </Section>
    </PrefPage>
  );
}

/** 换了版本重新读。 */
const digestOf = (name: string) => (JSON.parse(raw.value) as { skills: { skill: { name: string }; digest: string }[] }).skills.find((row) => row.skill.name === name)?.digest ?? "";

// ---------- 添加 ----------

/** 从哪取（核心 `skills.fetch` 的参数） */
interface Fetch {
  source: string;
  path?: string;
  only?: string;
}

/** 取一个来看：正在取它的转着，别的先不能点。 */
interface Fetching {
  busy: string;
  off: boolean;
  run: (key: string, ask: Fetch, home?: boolean) => void;
}

function FetchButton(props: { on: Fetching; id: string; ask: () => Fetch | null; home?: boolean; main?: boolean; children: ComponentChildren }) {
  const { on, id } = props;
  const click = () => {
    const ask = props.ask();
    if (ask) on.run(id, ask, props.home);
  };
  return (
    <Btn tone={props.main ? "pri" : undefined} busy={on.busy === id} disabled={on.off || on.busy !== ""} onClick={click}>
      {props.children}
    </Btn>
  );
}

/** 来源里的一段。 */
function ShelfRows(props: { rows: ShelfRow[]; now: ShelfNow; on: Fetching }) {
  return (
    <List>
      {props.rows.map((row) => (
        <ListRow key={row.index} class="mcp-row">
          <Tile mark={row.mark} />
          <Named name={row.name} from={row.at} about={row.about} />
          {row.able ? (
            <FetchButton on={props.on} id={`${row.url}\n${row.index}`} ask={() => read<Fetch | null>(source_skill(props.now.got, row.url, row.index))}>
              {row.act}
            </FetchButton>
          ) : (
            <Cell>{row.act}</Cell>
          )}
        </ListRow>
      ))}
    </List>
  );
}

/** 取回来、还没装的一批：看过内容、要留意的几处，再装。 */
function PickPage(props: { source: string; fetched: string; off: boolean; onBack: () => void; onDone: () => void }) {
  const { fetched } = props;
  const [picked, setPicked] = useState<string[]>(() => {
    const { list } = read<Pick>(skill_found(fetched, []));
    // 只有一个的直接选中
    return list.length === 1 && !list[0].bad ? [list[0].name] : [];
  });
  // 主机上的文件夹里的：留在原处，还是拷一份
  const [ways] = useState(() => read<Way[]>(skill_adding(props.source)));
  const [stay, setStay] = useState(ways[0]?.stay ?? false);
  const [busy, setBusy] = useState(false);
  const [bad, setBad] = useState("");
  const view = read<Pick>(skill_found(fetched, picked));
  const key = read<{ key: string }>(fetched).key;
  const off = props.off || busy;
  const many = view.list.length > 1;
  const able = view.list.filter((one) => !one.bad).map((one) => one.name);
  const install = async () => {
    setBusy(true);
    setBad("");
    try {
      take(await call("skills.add", { key, names: picked, anyway: view.anyway, stay }));
    } catch (err) {
      setBad(reason(err));
      setBusy(false);
      return;
    }
    props.onDone();
  };
  const open = (name: string, file: string) => (dialog.value = { kind: "text", title: name, ask: { key, name }, file });
  const side = (
    <button class="btn pri ly-create" disabled={off || picked.length === 0} onClick={() => void install()}>
      {busy && <i class="spin" />}
      {view.action}
    </button>
  );
  return (
    <PrefPage title={t("添加技能")} note={props.source} side={side} onBack={props.onBack} wide class="mcp skl">
      {bad && (
        <div class="mcp-strip">
          <Strip icon="circleX" tone="bad">
            <span>{bad}</span>
          </Strip>
        </div>
      )}
      <Section
        title={t("技能")}
        count={view.list.length}
        side={many && able.length > 1 && <PCheck label={t("全选")} on={picked.length === able.length} disabled={off} onChange={(on) => setPicked(on ? able : [])} />}
      >
        <List>
          {view.list.map((one) => (
            <ListRow key={one.name} class="mcp-row tall">
              {many && (
                <PCheck
                  label=""
                  on={picked.includes(one.name)}
                  disabled={off || one.bad !== ""}
                  onChange={(on) => setPicked((all) => (on ? [...all, one.name] : all.filter((name) => name !== one.name)))}
                />
              )}
              <Tile mark={one.mark} />
              <span class="mcp-entry">
                <b>
                  {one.name}
                  <small class="mcp-by">{one.size}</small>
                </b>
                {one.about && <small>{one.about}</small>}
                {one.bad && <small class="warn">{one.bad}</small>}
                {one.warn && <small class="warn">{one.warn}</small>}
                <Findings list={one.findings} onOpen={(file) => open(one.name, file)} />
              </span>
              <Btn onClick={() => open(one.name, "")}>{t("查看内容")}</Btn>
            </ListRow>
          ))}
        </List>
        {view.note && <p class="pf-lead after">{view.note}</p>}
      </Section>
      {ways.length > 0 && (
        <Section title={t("位置")}>
          <Ways ways={ways} stay={stay} disabled={off} onPick={setStay} />
        </Section>
      )}
    </PrefPage>
  );
}

/** 添加页的输入框里写着的：看过一批回来还在，离开这一页才清掉 */
const typed = signal("");
/** 「从此主机添加…」正在取时的 [`Fetching::busy`] */
const FOLDER = "folder";

function AddPage(props: { off: boolean }) {
  const [busy, setBusy] = useState("");
  const [bad, setBad] = useState("");
  // `home`：装完回清单；从来源里点的留在这一页，那一行变成「已安装」
  const [got, setGot] = useState<{ source: string; fetched: string; home: boolean } | null>(null);
  const [browsing, setBrowsing] = useState(false);
  // 改了框里的字、离开了：回来的不要了
  const turn = useRef(0);
  useEffect(
    () => () => {
      turn.current++;
      typed.value = "";
    },
    [],
  );
  const run = (key: string, ask: Fetch, home = false) => {
    if (busy || props.off) return;
    const mine = ++turn.current;
    setBusy(key);
    setBad("");
    call("skills.fetch", ask).then(
      (fetched) => {
        if (mine !== turn.current) return;
        setBusy("");
        setGot({ source: ask.source, fetched: JSON.stringify(fetched), home });
      },
      (err) => {
        if (mine !== turn.current) return;
        setBusy("");
        setBad(reason(err));
      },
    );
  };
  const type = (text: string) => {
    turn.current++;
    typed.value = text;
    setBusy("");
    setBad("");
  };
  const { source, query } = read<{ source: string; query: string }>(skill_typed(typed.value));
  const keys = (event: KeyboardEvent) => {
    if (event.key === "Enter" && !event.isComposing && source) run(source, { source }, true);
    if (event.key !== "Escape" || !typed.value) return;
    event.stopPropagation();
    type("");
  };
  const on: Fetching = { busy, off: props.off, run };
  const bar = <FilterField search class="mcp-find" box={autofocus} value={typed.value} placeholder={t("搜索，或粘贴仓库地址、主机上的目录")} onInput={type} onKeyDown={keys} />;
  const side = (
    <>
      {can("sources") && <Aside onClick={() => go("/manage/sources")}>{t("来源|列表")}</Aside>}
      <Aside busy={busy === FOLDER} disabled={props.off || busy !== ""} onClick={() => setBrowsing(true)}>
        {t("从此主机添加…")}
      </Aside>
    </>
  );
  const common = (
    <Section title={t("常用来源")}>
      <List>
        {read<{ source: string; by: string; mark: Mark }[]>(skill_sources()).map((one) => (
          <ListRow key={one.source} class="mcp-row">
            <Tile mark={one.mark} />
            <Named name={one.by} about={one.source} />
            <FetchButton on={on} id={one.source} ask={() => ({ source: one.source })}>
              {t("查看")}
            </FetchButton>
          </ListRow>
        ))}
      </List>
    </Section>
  );
  const page = (
    <PrefPage title={t("添加技能")} side={side} onBack={() => go(HOME)} bar={bar} wide class="mcp skl">
      {bad && (
        <div class="mcp-strip">
          <Strip icon="circleX" tone="bad">
            <span>{bad}</span>
          </Strip>
        </div>
      )}
      {source ? (
        <Section title={t("来源")}>
          <List>
            <ListRow class="mcp-row">
              <code class="skl-source">{source}</code>
              <FetchButton on={on} id={source} ask={() => ({ source })} home main>
                {t("继续")}
              </FetchButton>
            </ListRow>
          </List>
        </Section>
      ) : raw.value ? (
        <Shelf mcp={false} text={query} have={raw.value} rest={common}>
          {(section, now) => <ShelfRows rows={section.rows} now={now} on={on} />}
        </Shelf>
      ) : (
        <List>
          <Nothing>{waiting()}</Nothing>
        </List>
      )}
      {browsing && (
        <DirBrowser
          title={t("选择文件夹")}
          onClose={() => setBrowsing(false)}
          onPick={(dir) => {
            setBrowsing(false);
            run(FOLDER, { source: dir }, true);
          }}
        />
      )}
    </PrefPage>
  );
  // 看内容时这一页还在：回来停在原处，问到的不用再问
  return (
    <>
      {got && <PickPage source={got.source} fetched={got.fetched} off={props.off} onBack={() => setGot(null)} onDone={() => (got.home ? go(HOME) : setGot(null))} />}
      <div class="pf-keep" hidden={got !== null}>
        {page}
      </div>
    </>
  );
}

// ---------- 对话框 ----------

/** 看内容。 */
function TextDialog(props: { title: string; ask: object; file: string; onClose: () => void }) {
  const [file, setFile] = useState(props.file);
  return (
    <Dialog title={props.title} onClose={props.onClose} width={820} class="mdlg skl-dlg">
      <div class="skl-roll">
        <Reader ask={props.ask} file={file} onFile={setFile} />
      </div>
      <div class="dbtns">
        <button class="btn" onClick={props.onClose}>
          {t("关闭")}
        </button>
      </div>
    </Dialog>
  );
}

/** 放哪：留在原处，还是移到 Kuai。只有一种的写一句说明。 */
export function Ways(props: { ways: Way[]; stay: boolean; disabled?: boolean; onPick: (stay: boolean) => void }) {
  const { ways, stay } = props;
  if (ways.length === 1) return <p class="skl-said">{ways[0].note}</p>;
  return (
    <div class="dopts" role="radiogroup">
      {ways.map((way) => (
        <button key={way.title} type="button" role="radio" aria-checked={way.stay === stay} class={`dopt ${way.stay === stay ? "on" : ""}`} disabled={props.disabled} onClick={() => props.onPick(way.stay)}>
          <i class="radio" />
          <span>
            <b>{way.title}</b>
            <small>{way.note}</small>
          </span>
        </button>
      ))}
    </div>
  );
}

/** 各程序自有的：看内容。几个的先列出来。 */
function OwnDialog(props: { own: Own; desk: Desk; onClose: () => void }) {
  const { own, desk } = props;
  const [list] = useState(() => (own.count > 0 ? (read<Adopt | null>(skill_adopting(desk.raw, own.paths))?.picks ?? []) : []));
  const [at, setAt] = useState(own.count > 0 ? "" : own.paths[0]);
  const [file, setFile] = useState("");
  const one = list.find((it) => it.path === at);
  return (
    <Dialog title={one?.name ?? own.name} onClose={props.onClose} width={820} class="mdlg mcp-dlg skl-dlg">
      <div class="skl-roll">
        {at ? (
          <Reader key={at} ask={{ path: at }} file={file} desk={desk} onFile={setFile} />
        ) : (
          <List>
            {list.map((it) => (
              <ListRow key={it.path} class="mcp-row" onClick={() => (setFile(""), setAt(it.path))}>
                <Named name={it.name} about={it.about} />
                <Icon name="right" />
              </ListRow>
            ))}
          </List>
        )}
      </div>
      <div class="dbtns">
        {one && (
          <button class="btn ghost mcp-left" onClick={() => setAt("")}>
            {t("返回")}
          </button>
        )}
        <button class="btn" onClick={props.onClose}>
          {t("关闭")}
        </button>
        {own.adopt && (
          <button class="btn pri" onClick={() => (dialog.value = { kind: "adopt", own, desk })}>
            {own.adopt}
          </button>
        )}
      </div>
    </Dialog>
  );
}

/** 由 Kuai 接管：选哪几个，留在原处还是移过来，以后新增的加不加。 */
function AdoptDialog(props: { own: Own; desk: Desk; onClose: () => void }) {
  const { desk } = props;
  const [view] = useState(() => read<Adopt | null>(skill_adopting(desk.raw, props.own.paths)));
  const [picked, setPicked] = useState(() => view?.picks.map((one) => one.path) ?? []);
  const [stay, setStay] = useState(view?.ways[0]?.stay ?? true);
  const [auto, setAuto] = useState(true);
  const [busy, setBusy] = useState(false);
  const [bad, setBad] = useState("");
  useEffect(() => {
    if (!view) props.onClose();
  }, []);
  if (!view) return null;
  const many = view.picks.length > 0;
  const full = picked.length === view.picks.length;
  const run = async () => {
    setBusy(true);
    setBad("");
    try {
      desk.take(await desk.call("skills.adopt", { paths: many ? picked : props.own.paths, stay, auto: view.auto !== "" && stay && full && auto }));
    } catch (err) {
      setBad(reason(err));
      setBusy(false);
      return;
    }
    props.onClose();
  };
  return (
    <Dialog title={view.title} onClose={props.onClose} width={540} closable={!busy} class="mdlg skl-dlg">
      <div class="skl-roll">
        <p class="skl-said skl-at">{view.at}</p>
        {many && (
          <div class="skl-picks">
            {view.picks.map((one) => (
              <div key={one.path} title={one.about}>
                <PCheck label={one.name} on={picked.includes(one.path)} disabled={busy} onChange={(on) => setPicked((all) => (on ? [...all, one.path] : all.filter((path) => path !== one.path)))} />
                <small>{one.about}</small>
              </div>
            ))}
          </div>
        )}
        <Ways ways={view.ways} stay={stay} disabled={busy} onPick={setStay} />
        {view.auto && stay && <PCheck label={view.auto} on={auto && full} disabled={busy || !full} onChange={setAuto} />}
      </div>
      {bad && <p class="dbad">{bad}</p>}
      <div class="dbtns">
        <Cancel disabled={busy} />
        <button class="btn pri" disabled={busy || (many && picked.length === 0)} onClick={() => void run()}>
          {busy && <i class="spin" />}
          {view.action}
        </button>
      </div>
    </Dialog>
  );
}

/** 整个来源的停止管理、删除。 */
function ReleaseDialog(props: { source: string; onClose: () => void }) {
  const [view] = useState(() => {
    const names = read<Release | null>(skill_releasing(raw.value, props.source, ""))?.names ?? [];
    return names.length > 0 ? read<Release>(skill_releasing(raw.value, props.source, withAlso())) : null;
  });
  const [keep, setKeep] = useState(false);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    if (!view) props.onClose();
  }, []);
  if (!view) return null;
  const run = async () => {
    setBusy(true);
    await change("skills.remove", { names: view.names, keep });
    props.onClose();
  };
  return (
    <Dialog title={view.title} onClose={props.onClose} width={440} closable={!busy}>
      {view.body && <p class="dbody">{view.body}</p>}
      {view.keep && <Check label={view.keep} on={keep} onChange={setKeep} />}
      <div class="dbtns">
        <Cancel disabled={busy} />
        <button class="btn dgr" disabled={busy} onClick={() => void run()}>
          {busy && <i class="spin" />}
          {view.action}
        </button>
      </div>
    </Dialog>
  );
}

/** 放好的链接被人动过：恢复，还是保持现状。 */
function MendDialog(props: { name: string; program: string; onClose: () => void }) {
  const [view] = useState(() => read<Mend | null>(skill_mending(raw.value, props.name, props.program)));
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    if (!view) props.onClose();
  }, []);
  if (!view) return null;
  const run = async (back: boolean) => {
    setBusy(true);
    await change("skills.mend", { name: props.name, program: props.program, back });
    props.onClose();
  };
  return (
    <Dialog title={view.title} onClose={props.onClose} width={420} closable={!busy}>
      <p class="dbody">{view.body}</p>
      <div class="dbtns">
        <button class="btn" disabled={busy} onClick={() => void run(false)}>
          {view.leave}
        </button>
        <button class="btn pri" disabled={busy} onClick={() => void run(true)}>
          {view.back}
        </button>
      </div>
    </Dialog>
  );
}

/** 本地改了什么。 */
function ChangesDialog(props: { name: string; onClose: () => void }) {
  const [changed] = useState(() => oneOf(props.name)?.changed ?? []);
  const got = useTouched(props.name, changed);
  return (
    <Dialog title={`${props.name} · ${t("本地已修改")}`} onClose={props.onClose} width={820} class="mdlg skl-dlg">
      <div class="skl-roll">
        {!got && <p class="skl-said">{t("正在读取…")}</p>}
        {got?.error && <p class="skl-said bad">{got.error}</p>}
        {got?.files?.length === 0 && <p class="skl-said">{t("无改动")}</p>}
        {got?.files?.map((one) => <Edits key={one.file} one={one} />)}
      </div>
      <div class="dbtns">
        <button class="btn" onClick={props.onClose}>
          {t("关闭")}
        </button>
      </div>
    </Dialog>
  );
}

/** 更新：改过的选哪些换成新版，要留意的几处列出来。 */
function UpdateDialog(props: { name: string; changed: string[]; findings: string; onClose: () => void }) {
  const { name, changed } = props;
  const [findings, setFindings] = useState(props.findings);
  const [chosen, setChosen] = useState<string[]>([]);
  const [open, setOpen] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [bad, setBad] = useState("");
  const got = useTouched(name, changed);
  const files = got?.files ?? [];
  const view = read<Update>(skill_updating(name, got?.files ? files.length > 0 : true, findings));
  const send = async () => {
    setBusy(true);
    setBad("");
    try {
      const done = await call<{ shelf: object; findings?: object[] }>("skills.update", { name, take: chosen, anyway: view.anyway });
      take(done.shelf);
      if (!done.findings?.length) return props.onClose();
      setFindings(JSON.stringify(done.findings));
    } catch (err) {
      setBad(reason(err));
    }
    setBusy(false);
  };
  const turn = (list: string[], file: string) => (list.includes(file) ? list.filter((one) => one !== file) : [...list, file]);
  return (
    <Dialog title={view.title} onClose={props.onClose} width={640} closable={!busy} class="mdlg skl-dlg">
      <div class="skl-roll">
        {view.warn && <p class="skl-said warn">{view.warn}</p>}
        <Findings list={view.findings} />
        {view.note && <p class="skl-said">{view.note}</p>}
        {view.lead && <p class="skl-said plain">{view.lead}</p>}
        {!got && <p class="skl-said">{t("正在读取…")}</p>}
        {files.map((one) => (
          <div key={one.file} class="skl-take">
            <div>
              <button type="button" aria-expanded={open.includes(one.file)} title={one.file} onClick={() => setOpen(turn(open, one.file))}>
                <Icon name={open.includes(one.file) ? "down" : "right"} />
                <code>{one.file}</code>
              </button>
              <PCheck label={t("换成新版")} on={chosen.includes(one.file)} disabled={busy} onChange={() => setChosen(turn(chosen, one.file))} />
            </div>
            {open.includes(one.file) && <Edits one={one} />}
          </div>
        ))}
      </div>
      {(bad || got?.error) && <p class="dbad">{bad || got?.error}</p>}
      <div class="dbtns">
        <Cancel disabled={busy} />
        <button class="btn pri" disabled={busy || !got?.files} onClick={() => void send()}>
          {busy && <i class="spin" />}
          {view.action}
        </button>
      </div>
    </Dialog>
  );
}

/** 确认会话里加的：看过内容和要留意的几处，「删除」「允许」。 */
function AllowDialog(props: { name: string; onClose: () => void }) {
  const [busy, setBusy] = useState(false);
  // 看到的是打开时的那一版：之后又变了的，主机不认，重新来过
  const [view] = useState(() => read<Allow | null>(skill_allow(raw.value, props.name)));
  const [text, setText] = useState<Text | null>(null);
  const [file, setFile] = useState("");
  useEffect(() => {
    if (!view) props.onClose();
  }, []);
  if (!view) return null;
  const run = async (method: string, params: object) => {
    setBusy(true);
    await change(method, params);
    props.onClose();
  };
  return (
    <Dialog title={view.title} onClose={props.onClose} width={820} closable={!busy} class="mdlg mcp-dlg skl-dlg">
      <div class="skl-roll">
        <p class="skl-said">{view.from}</p>
        {view.about && <p class="skl-said plain">{view.about}</p>}
        {text?.warn && <p class="skl-said warn">{text.warn}</p>}
        {text && <Findings list={text.findings} onOpen={setFile} />}
        {text?.note && <p class="skl-said">{text.note}</p>}
        <Reader ask={{ name: view.name }} file={file} onFile={setFile} onText={setText} />
      </div>
      <div class="dbtns">
        <button class="btn ghost dgr mcp-left" disabled={busy} onClick={() => void run("skills.remove", { name: view.name })}>
          {t("删除")}
        </button>
        <Cancel disabled={busy} />
        {/* 没看到内容以前不能允许 */}
        <button class="btn pri" disabled={busy || !text} onClick={() => void run("skills.allow", { name: view.name, digest: view.digest })}>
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
    case "text":
      return <TextDialog title={now.title} ask={now.ask} file={now.file} onClose={close} />;
    case "changes":
      return <ChangesDialog name={now.name} onClose={close} />;
    case "update":
      return <UpdateDialog name={now.name} changed={now.changed} findings={now.findings} onClose={close} />;
    case "allow":
      return <AllowDialog name={now.name} onClose={close} />;
    case "mend":
      return <MendDialog name={now.name} program={now.program} onClose={close} />;
    case "own":
      return <OwnDialog own={now.own} desk={now.desk} onClose={close} />;
    case "adopt":
      return <AdoptDialog own={now.own} desk={now.desk} onClose={close} />;
    case "release":
      return <ReleaseDialog source={now.source} onClose={close} />;
    default:
      return null;
  }
}

export function SkillsSection(props: { add: boolean; skill?: string }) {
  // 删除时写别的主机跟不跟着删
  useSync();
  void lang.value;
  void tick.value;
  const live = link.value.phase === "live";
  // 回到这一页、重连上、同步过来新的：再读一遍（命令行、会话里可能加过）
  const turn = core()?.sync_turn() ?? 0;
  useEffect(() => {
    void loadSkills();
  }, [live, generation.value, turn]);
  // 旧版主机没有这一页（换过来的、收藏的网址）
  const none = live && !can("skill_lib");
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
      {props.add ? <AddPage off={!live} /> : props.skill ? <OnePage key={props.skill} name={props.skill} off={!live} /> : <ListPage off={!live} />}
      {(raw.value || dialog.value?.kind === "text") && <Dialogs />}
    </>
  );
}
