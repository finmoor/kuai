// 「管理此主机 › 概览」：三张走势，谁在占着（会话、进程、端口），磁盘、显卡、此主机。看得见才要；写成什么字、怎么合并排序由
// 核心定（`fr_front::uses`），同电脑版 overview_page。
import type { ComponentChildren } from "preact";
import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import { trend_spans, trend_view } from "./core/fr_web";
import { type HostFact, infoOf, type InfoView, type Meter, per, useSeen, useWatch } from "./HostInfo";
import { loopback } from "./hostUrl";
import { ProgramIcon, Icon } from "./icons";
import { lang, t, tf } from "./i18n";
import { Lead, PrefPage } from "./prefs";
import { call, can, generation, go, hostName, hostVersion, link, usesView, via } from "./state";
import { attempt, confirm, copyText } from "./ui";
import "./overview.css";

type Line = [number, number][][];

interface Spot {
  when: string;
  cpu: number;
  mem: number | null;
  size: string;
  down: string;
  up: string;
  at: [number, number, number, number];
}

interface TrendView {
  cpu: Line;
  mem: Line;
  down: Line;
  up: Line;
  top: string;
  from: string;
  spots: (Spot | null)[];
}

interface Tag {
  term: string;
  title: string;
  place: string;
  icon: string;
  color: string;
  state: string;
  ask: boolean;
  sleep: boolean;
}

interface Text {
  before: string;
  hit: string;
  after: string;
}

interface Ending {
  pid: number;
  started: number;
  title: string;
  lines: string[];
}

interface UseRow {
  key: string;
  open: boolean | null;
  sub: boolean;
  name: Text;
  script: Text;
  note: Text;
  port: Text;
  by: Tag | null;
  cpu: string;
  mem: string;
  scope: string;
  anywhere: boolean;
  web: number | null;
  end: Ending | null;
}

interface Found {
  rows: UseRow[];
  all: number;
  count: string;
}

interface UsesView {
  split: { name: string; size: string; part: number }[];
  sessions: { tag: Tag; cpu: string; mem: string; procs: UseRow[] }[];
  procs: Found;
  ports: Found;
}

/** 搜什么、照哪样排、点开了哪些 */
interface Look {
  query: string;
  by_mem: boolean;
  open: string[];
}

type Tab = "sessions" | "procs" | "ports";

// ---------- 走势 ----------

/** 走势没要到，隔多久再要（毫秒） */
const RETRY = 15_000;

/** 一直要着走势：来了新的点再要一次。 */
function useTrend(on: boolean, span: string, every: number): { raw: string; span: string } | null {
  const [got, setGot] = useState<{ raw: string; span: string } | null>(null);
  useEffect(() => {
    if (!on) return;
    let gone = false;
    let timer = 0;
    const round = async () => {
      let wait = RETRY;
      try {
        const raw = JSON.stringify(await call("system.trend", { span }));
        if (gone) return;
        setGot({ raw, span });
        wait = every;
      } catch {
        // 断了、出错：隔一会儿再要
      }
      if (!gone) timer = window.setTimeout(() => void round(), wait);
    };
    void round();
    return () => {
      gone = true;
      window.clearTimeout(timer);
    };
  }, [on, span, generation.value]);
  return got;
}

/** 一张图：线、刻度、指着的那一刻。 */
function Plot(props: { label: string; sets: { line: Line; part: string; at: number }[]; marks: [string, string]; near: { x: number; spot: Spot } | null; onAim: (aim: number | null) => void }) {
  const { sets, near, onAim } = props;
  const points = (run: [number, number][]) => run.map(([x, y]) => `${(x * 300).toFixed(1)},${(y * 100).toFixed(1)}`);
  return (
    <div
      class="ov-plot"
      onPointerMove={(event) => {
        const box = event.currentTarget.getBoundingClientRect();
        onAim(Math.min(1, Math.max(0, (event.clientX - box.left) / box.width)));
      }}
      onPointerLeave={() => onAim(null)}
    >
      <svg viewBox="0 0 300 100" preserveAspectRatio="none" role="img" aria-label={props.label}>
        {sets.map((set) =>
          set.line.map((run) => (
            <g key={`${set.at} ${run[0][0]}`} class={`p-${set.part}`}>
              <path class="ov-area" d={`M${(run[0][0] * 300).toFixed(1)},100 L${points(run).join(" L")} L${(run[run.length - 1][0] * 300).toFixed(1)},100 Z`} />
              <path class="ov-line" d={`M${points(run).join(" L")}`} />
            </g>
          )),
        )}
      </svg>
      <span class="ov-y">{props.marks[0]}</span>
      {props.marks[1] && <span class="ov-y half">{props.marks[1]}</span>}
      {near && <i class="ov-cross" style={{ left: `${near.x * 100}%` }} />}
      {near && sets.map((set) => <i key={set.at} class={`ov-dot p-${set.part}`} style={{ left: `${near.x * 100}%`, top: `${near.spot.at[set.at] * 100}%` }} />)}
    </div>
  );
}

function Charts(props: { info: InfoView | null; lines: TrendView | null }) {
  const { info, lines } = props;
  const [aim, setAim] = useState<number | null>(null);
  const last = Math.max((lines?.spots.length ?? 0) - 1, 1);
  const index = aim === null ? -1 : Math.round(aim * last);
  const spot = lines?.spots[index] ?? null;
  const near = spot && { x: index / last, spot };
  const none: Line = [];
  const cpu = spot ? spot.cpu : info?.cpu;
  const mem = spot ? spot.mem : info?.mem.percent;
  const axis = (
    <footer>
      <span>{lines?.from}</span>
      {spot && <b>{spot.when}</b>}
      <span>{t("现在")}</span>
    </footer>
  );
  const flow = (part: string, icon: string, tip: string, rate?: string) => (
    <span title={tip} class={`p-${part}`}>
      <Icon name={icon} />
      {rate || "—"}
    </span>
  );
  return (
    <div class="ov-charts">
      <section class="ov-tile">
        <header>
          <b>CPU</b>
          <small>{info?.cores}</small>
          <strong>{per(cpu)}</strong>
        </header>
        <Plot label={`CPU ${per(cpu)}`} sets={[{ line: lines?.cpu ?? none, part: "cpu", at: 0 }]} marks={["100%", "50%"]} near={near} onAim={setAim} />
        {axis}
      </section>
      <section class="ov-tile">
        <header>
          <b>{t("内存")}</b>
          <small>{spot ? spot.size : info?.mem.pair}</small>
          <strong>{per(mem)}</strong>
        </header>
        <Plot label={`${t("内存")} ${per(mem)}`} sets={[{ line: lines?.mem ?? none, part: "mem", at: 1 }]} marks={["100%", "50%"]} near={near} onAim={setAim} />
        {axis}
      </section>
      <section class="ov-tile">
        <header>
          <b>{t("网络")}</b>
          <span class="ov-net">
            {flow("cpu", "arrowDownToLine", t("下行"), spot ? spot.down : info?.down)}
            {flow("mem", "arrowUpFromLine", t("上行"), spot ? spot.up : info?.up)}
          </span>
        </header>
        <Plot
          label={t("网络")}
          sets={[
            { line: lines?.down ?? none, part: "cpu", at: 2 },
            { line: lines?.up ?? none, part: "mem", at: 3 },
          ]}
          marks={[lines?.top ?? "", ""]}
          near={near}
          onAim={setAim}
        />
        {axis}
      </section>
    </div>
  );
}

// ---------- 谁在占着 ----------

/** 标出搜到的字。 */
const Mark = ({ text }: { text: Text }) => (
  <>
    {text.before}
    {text.hit && <mark>{text.hit}</mark>}
    {text.after}
  </>
);
const whole = (text: Text) => text.before + text.hit + text.after;

const openSession = (term: string) => go(`/s/${encodeURIComponent(term)}`);

/** 在浏览器里打开主机上的这个端口用什么网址；打不开的是 null。 */
function portUrl(row: UseRow): string | null {
  if (row.web === null || via) return null;
  if (loopback(location.href)) return `http://localhost:${row.web}`;
  return row.anywhere ? `http://${location.hostname}:${row.web}` : null;
}

const end = async (one: Ending) => {
  const ok = await confirm({ title: one.title, body: one.lines.join("\n"), action: t("结束"), danger: true });
  if (ok) await attempt(() => call("system.end", { pid: one.pid, started: one.started }));
};

const Act = (props: { icon: string; tip: string; onClick: () => void }) => (
  <button
    class="ib ov-act"
    title={props.tip}
    aria-label={props.tip}
    onClick={(event) => {
      event.stopPropagation();
      props.onClick();
    }}
  >
    <Icon name={props.icon} />
  </button>
);

const Logo = ({ tag }: { tag: Tag }) => <ProgramIcon icon={tag.icon || "prompt"} color={tag.color} />;

const Turn = ({ open }: { open: boolean }) => <Icon name="right" class={`tw ${open ? "open" : ""}`} />;

/** 点得开的一行：鼠标、回车都行。 */
const opener = (open: boolean, turn: () => void) => ({
  role: "button" as const,
  tabIndex: 0,
  "aria-expanded": open,
  onClick: turn,
  onKeyDown: (event: KeyboardEvent) => {
    if (event.key !== "Enter" || event.target !== event.currentTarget) return;
    event.preventDefault();
    turn();
  },
});

function Row(props: { row: UseRow; ports?: boolean; inside?: boolean; onTurn: (key: string) => void }) {
  const { row, ports, inside } = props;
  const url = portUrl(row);
  const port = whole(row.port) && (
    <span class={ports ? "num" : "port"}>
      <Mark text={row.port} />
    </span>
  );
  return (
    <div class={`ov-r ${row.sub ? "sub" : ""} ${inside ? "in" : ""}`} {...(row.open === null ? {} : opener(row.open, () => props.onTurn(row.key)))}>
      <span class="ov-n">
        {!inside && !ports && !row.sub && (row.open === null ? <i class="tw" /> : <Turn open={row.open} />)}
        {ports && port}
        <b title={whole(row.name)}>
          <Mark text={row.name} />
        </b>
        {whole(row.script) && (
          <small class="arg" title={whole(row.script)}>
            <Mark text={row.script} />
          </small>
        )}
        <small>
          <Mark text={row.note} />
        </small>
        {!ports && port}
      </span>
      {!inside && (
        <span class="ov-c2">
          {row.by && !row.sub ? (
            <button
              class="ov-who"
              title={tf("打开会话：{name}", { name: row.by.title })}
              onClick={(event) => {
                event.stopPropagation();
                if (row.by) openSession(row.by.term);
              }}
            >
              <Logo tag={row.by} />
              <span>{row.by.title}</span>
            </button>
          ) : (
            !row.sub && <span class="ov-who none">—</span>
          )}
        </span>
      )}
      {ports ? (
        <span class="ov-c3">{row.scope}</span>
      ) : (
        <>
          <em>{row.cpu}</em>
          <em class="on m">{row.mem}</em>
        </>
      )}
      <u>
        {url && <Act icon="globe" tip={t("在浏览器中打开")} onClick={() => window.open(url, "_blank", "noopener,noreferrer")} />}
        {row.end && <Act icon="x" tip={tf("结束 {name}", { name: whole(row.name) })} onClick={() => row.end && void end(row.end)} />}
      </u>
    </div>
  );
}

function Sessions(props: { seen: UsesView; onTurn: (key: string) => void }) {
  const { split, sessions } = props.seen;
  return (
    <>
      {split.length > 0 && (
        <>
          <div class="ov-split">
            {split.map((one, index) => (
              <i key={index} class={`s${index}`} style={{ width: `${one.part * 100}%` }} />
            ))}
          </div>
          <div class="ov-legend">
            {split.map((one, index) => (
              <span key={index}>
                <i class={`s${index}`} />
                {one.name} {one.size}
              </span>
            ))}
          </div>
        </>
      )}
      {sessions.length === 0 ? (
        <p class="ov-none">{t("没有打开的会话")}</p>
      ) : (
        <div class="ov-tab">
          <div class="ov-r h">
            <span>{t("会话")}</span>
            <em>CPU</em>
            <em class="m">{t("内存")}</em>
            <u />
          </div>
          {sessions.map((one) => {
            const open = one.procs.length > 0;
            const { tag } = one;
            return (
              <div key={tag.term} class={open ? "ov-g open" : "ov-g"}>
                <div class="ov-r" {...opener(open, () => props.onTurn(tag.term))}>
                  <span class="ov-n ses">
                    <Turn open={open} />
                    <Logo tag={tag} />
                    <b title={tag.title}>{tag.title}</b>
                    <small class="arg">{tag.place}</small>
                    {tag.state && <small class={`st ${tag.ask ? "ask" : ""}`}>{tag.state}</small>}
                  </span>
                  <em>{one.cpu}</em>
                  <em class="on m">{one.mem}</em>
                  <u>
                    {tag.sleep && <Act icon="moon" tip={t("休眠，释放内存")} onClick={() => void attempt(() => call("session.sleep", { id: tag.term }))} />}
                    <Act icon="arrowR" tip={t("打开会话")} onClick={() => openSession(tag.term)} />
                  </u>
                </div>
                {one.procs.map((row) => (
                  <Row key={row.key} row={row} inside onTurn={props.onTurn} />
                ))}
              </div>
            );
          })}
        </div>
      )}
    </>
  );
}

/** 进程、端口两栏。 */
function List(props: { found: Found; ports: boolean; look: Look; onLook: (look: Partial<Look>) => void; onTurn: (key: string) => void }) {
  const { found, ports, look, onLook } = props;
  const by = (mem: boolean, name: string) => (
    <em class={mem ? "m" : ""}>
      <button class={look.by_mem === mem ? "on" : ""} aria-pressed={look.by_mem === mem} onClick={() => onLook({ by_mem: mem })}>
        {name}
        {look.by_mem === mem && <Icon name="down" />}
      </button>
    </em>
  );
  return (
    <>
      <div class="ov-tab ps">
        <div class="ov-r h">
          <span>{ports ? t("端口") : t("名称")}</span>
          <span class="ov-c2">{t("会话")}</span>
          {ports ? (
            <span class="ov-c3">{t("访问范围")}</span>
          ) : (
            <>
              {by(false, "CPU")}
              {by(true, t("内存"))}
            </>
          )}
          <u />
        </div>
      </div>
      {found.rows.length === 0 ? (
        <p class="ov-none">
          {!look.query.trim() ? t("没有正在监听的端口") : ports ? t("没有匹配的端口") : t("没有匹配的进程")}
          {look.query.trim() && (
            <button class="btn sm" onClick={() => onLook({ query: "" })}>
              {t("清除搜索")}
            </button>
          )}
        </p>
      ) : (
        // 换了搜的、换了排法，从头看起
        <div class="ov-tab ps ov-list" key={`${ports} ${look.by_mem} ${look.query}`}>
          {found.rows.map((row) => (
            <Row key={`${row.key} ${row.sub}`} row={row} ports={ports} onTurn={props.onTurn} />
          ))}
        </div>
      )}
    </>
  );
}

/** 最近一份谁在占着，和它是不是全部进程。 */
function useUses(on: boolean, all: boolean): { raw: string; all: boolean } | null {
  const [got, setGot] = useState<{ raw: string; all: boolean } | null>(null);
  useWatch(on ? { method: "system.uses", params: { all } } : null, (raw) => setGot({ raw, all }));
  return got;
}

const START: Look = { query: "", by_mem: false, open: [] };

function Who(props: { on: boolean; sample: string | null }) {
  const [tab, setTab] = useState<Tab>("sessions");
  const [look, setLook] = useState<Look>(START);
  const uses = useUses(props.on, tab === "procs");
  const seen = useMemo<UsesView | null>(() => {
    const text = uses && usesView(uses.raw, props.sample ?? "", JSON.stringify(look));
    return text ? (JSON.parse(text) as UsesView) : null;
  }, [uses, look, lang.value, !props.sample]);
  const count = uses ? (JSON.parse(uses.raw) as { count: number }).count : 0;
  const change = (part: Partial<Look>) => setLook((old) => ({ ...old, ...part }));
  const turn = (key: string) => setLook((old) => ({ ...old, open: old.open.includes(key) ? old.open.filter((one) => one !== key) : [...old.open, key] }));
  const one = (id: Tab, name: string, n: number) => (
    <button class={tab === id ? "on" : ""} aria-pressed={tab === id} onClick={() => setTab(id)}>
      {name}
      {n > 0 && <small>{n}</small>}
    </button>
  );
  const found = tab === "ports" ? seen?.ports : seen?.procs;
  const waiting = !seen || !uses || (tab === "procs" && !uses.all);
  return (
    <section class="ov-tile ov-uses">
      <header>
        <span class="seg">
          {one("sessions", t("会话"), seen?.sessions.length ?? 0)}
          {one("procs", t("进程|分栏"), count)}
          {one("ports", t("端口|分栏"), seen?.ports.all ?? 0)}
        </span>
        {tab !== "sessions" && (
          <label class="ov-find">
            <Icon name="search" />
            <input
              value={look.query}
              placeholder={tab === "procs" ? t("搜索名称、PID、端口、会话") : t("搜索端口、程序、会话")}
              spellcheck={false}
              onInput={(event) => change({ query: event.currentTarget.value })}
              onKeyDown={(event) => {
                if (event.key !== "Escape" || !look.query) return;
                event.stopPropagation();
                change({ query: "" });
              }}
            />
            {look.query && <small>{found?.count}</small>}
            {look.query && (
              <button class="ib" title={t("清除")} aria-label={t("清除")} onClick={() => change({ query: "" })}>
                <Icon name="x" />
              </button>
            )}
          </label>
        )}
      </header>
      {waiting ? (
        <p class="ov-none">{t("正在读取…")}</p>
      ) : tab === "sessions" ? (
        <Sessions seen={seen} onTurn={turn} />
      ) : (
        <List found={tab === "ports" ? seen.ports : seen.procs} ports={tab === "ports"} look={look} onLook={change} onTurn={turn} />
      )}
    </section>
  );
}

// ---------- 右边 ----------

const Level = (props: { part: string; name: string; note?: string; percent?: number | null; high?: boolean }) => (
  <div class={`ov-m p-${props.part} ${props.high ? "warn" : ""}`}>
    <div>
      <span title={props.name}>{props.name}</span>
      {props.note && <em>{props.note}</em>}
      <b>{per(props.percent)}</b>
    </div>
    <i>
      <i style={{ width: `${props.percent ?? 0}%` }} />
    </i>
  </div>
);

const level = (part: string, one: Meter, note: string) => <Level key={one.name} part={part} name={one.name} note={note} percent={one.percent} high={one.high} />;

const Fact = ({ fact }: { fact: HostFact }) => (
  <div class="ov-kv" title={fact.tip || undefined}>
    <span>{fact.name}</span>
    <div>
      {fact.values.map((value) =>
        fact.copy ? (
          <button key={value} class="ov-copy" title={t("复制")} onClick={() => void copyText(value)}>
            {value}
          </button>
        ) : (
          <div key={value} title={value}>
            {value}
          </div>
        ),
      )}
      {fact.note && <small>{fact.note}</small>}
    </div>
  </div>
);

const Tile = (props: { head: ComponentChildren; children?: ComponentChildren }) => (
  <section class="ov-tile">
    <header>{props.head}</header>
    {props.children}
  </section>
);

function Side(props: { info: InfoView | null; lag: number | null }) {
  const { info, lag } = props;
  const one = (name: string, value: string): HostFact => ({ name, values: [value], note: "", copy: false, tip: "" });
  const facts = [...(info?.facts ?? [])];
  if (via && lag !== null) facts.push(one(t("延迟"), `${Math.max(1, Math.round(lag))} ms`));
  facts.push(one("Kuai", hostVersion()));
  return (
    <div class="ov-side">
      <div>
        <Tile head={<b>{t("磁盘")}</b>}>{info ? info.disks.map((disk) => level("disk", disk, disk.free)) : <Level part="disk" name="" />}</Tile>
        {info?.gpus.map((gpu, index) => (
          <Tile
            key={index}
            head={
              <>
                <b>{t("显卡")}</b>
                <small title={gpu.name}>{gpu.name}</small>
                <span class="ov-deg">{gpu.temp}</span>
              </>
            }
          >
            <Level part="gpu" name={t("占用")} percent={gpu.percent} />
            {level("gpu", gpu.mem, gpu.mem.pair)}
          </Tile>
        ))}
      </div>
      <Tile head={<b>{t("此主机")}</b>}>
        {facts.map((fact) => (
          <Fact key={fact.name} fact={fact} />
        ))}
      </Tile>
    </div>
  );
}

/** 「管理此主机 › 概览」：离开就停。 */
export function OverviewSection() {
  void lang.value;
  const live = link.value.phase === "live";
  const page = useRef<HTMLDivElement>(null);
  const on = useSeen(page) && live;
  const more = live && can("uses");
  const spans = useMemo(() => JSON.parse(trend_spans()) as [string, string, number][], [lang.value]);
  const [span, setSpan] = useState(0);
  const [sample, setSample] = useState<string | null>(null);
  const [lag, setLag] = useState<number | null>(null);
  useWatch(on ? { method: "system.watch", params: {} } : null, setSample, { lag: setLag });
  const trend = useTrend(on && more, spans[span][0], spans[span][2]);
  const info = sample ? infoOf(sample, hostName()) : null;
  const total = useMemo(() => (sample ? (JSON.parse(sample) as { mem: { total: number } }).mem.total : 0), [sample]);
  const lines = useMemo(() => (trend ? (JSON.parse(trend_view(trend.raw, trend.span, total)) as TrendView) : null), [trend, total, lang.value]);
  return (
    <PrefPage
      title={t("概览")}
      note={live ? (info ? info.brief : t("正在读取…")) : undefined}
      back="/manage"
      class="ov-page"
      box={page}
      side={
        more && (
          <span class="seg">
            {spans.map(([id, name], index) => (
              <button key={id} class={index === span ? "on" : ""} aria-pressed={index === span} onClick={() => setSpan(index)}>
                {name}
              </button>
            ))}
          </span>
        )
      }
    >
      {!live ? (
        <Lead>{t("主机未连接")}</Lead>
      ) : (
        <>
          {more ? <Charts info={info} lines={lines} /> : <Lead>{t("更新此主机的 Kuai 后可查看走势、进程和端口")}</Lead>}
          <div class="ov-two">
            {more && <Who on={on} sample={sample} />}
            <Side info={info} lag={lag} />
          </div>
        </>
      )}
    </PrefPage>
  );
}
