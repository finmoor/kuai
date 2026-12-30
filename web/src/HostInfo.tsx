// 主机信息：标题栏右边的占用和点开的弹层、主机菜单每行的占用、「管理此主机 › 概览」、SSH 主机的「负载」。数由 kuaid 量，只在看得见
// 时才要；写成什么字、哪里换颜色由核心定（`fr_front::system`）。
import type { ComponentChildren, RefObject } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import { computed, signal } from "@preact/signals";
import { system_hosts, system_view } from "./core/fr_web";
import type { Conn, Stream } from "./conn";
import { Icon } from "./icons";
import { lang, t, tf } from "./i18n";
import { ClockRows } from "./HostClock";
import { can, connection, generation, go, hostName, link, narrow, quietOn, via } from "./state";
import { Bar as LoadBar, type Part } from "./marks";
import { Lead, PrefPage } from "./prefs";
import { Popup } from "./ui";
import "./host.css";

interface Meter {
  name: string;
  percent: number | null;
  size: string;
  pair: string;
  high: boolean;
}

interface ProcessRow {
  pid: number;
  name: string;
  cpu: string;
  mem: string;
}

interface InfoView {
  system: string[];
  brief: string;
  cpu: number | null;
  cpu_model: string;
  cores: string;
  load: string[];
  mem: Meter;
  swap: Meter | null;
  disks: Meter[];
  disk: Meter | null;
  down: string;
  up: string;
  gpus: { name: string; temp: string; percent: number | null; mem: Meter }[];
  by_cpu: ProcessRow[];
  by_mem: ProcessRow[];
  heavy: string[];
}

interface HostView {
  host: string;
  name: string;
  on: boolean;
  disabled: boolean;
  state: string;
  dot: string;
  why: string;
  info: InfoView | null;
}

interface HostsView {
  hosts: HostView[];
  far: string[];
}

// ---------- 盯着 ----------

/** 断了、出错以后多久再盯（毫秒） */
const RETRY = 15_000;

/** 元素看得见（在屏幕里、标签页在前面）。 */
function useSeen(el: RefObject<HTMLElement | null>): boolean {
  const [seen, setSeen] = useState(false);
  useEffect(() => {
    if (!el.current) return;
    let inside = false;
    const tell = () => setSeen(inside && !document.hidden);
    const watcher = new IntersectionObserver((entries) => {
      inside = entries[entries.length - 1].isIntersecting;
      tell();
    });
    watcher.observe(el.current);
    document.addEventListener("visibilitychange", tell);
    return () => {
      watcher.disconnect();
      document.removeEventListener("visibilitychange", tell);
    };
  }, []);
  return seen;
}

/** 一直不结束的请求：每来一份叫一次 `got`；断了、出错隔一会儿再问。`home`：问登录的那台（主机名单在它上面）。 */
interface Watch {
  method: string;
  params: object;
  home?: boolean;
}

/** `ask` 是 null 时不问。`none`：这台量不了（不是 Linux 的 SSH 主机），不再问。 */
function useWatch(ask: Watch | null, got: (sample: string) => void, none?: () => void): void {
  const told = useRef({ got, none });
  told.current = { got, none };
  useEffect(() => {
    if (!ask) return;
    let gone = false;
    let stream: Stream | undefined;
    let own: Conn | undefined;
    let timer = 0;
    const stop = () => {
      stream?.cancel();
      own?.close();
    };
    const round = async () => {
      let supported = true;
      try {
        // 这个窗口看的不是登录的那台时另开一条
        if (ask.home && via) {
          const { conn, hello } = await quietOn("");
          own = conn;
          if (!hello.capabilities.includes("system")) return own.close();
        }
        const conn = own ?? connection();
        if (gone) return stop();
        if (conn) {
          stream = conn.stream(ask.method, ask.params, (head) => !gone && told.current.got(JSON.stringify(head.result)));
          const { head } = await stream.done;
          supported = (head.result as { supported?: boolean } | undefined)?.supported !== false;
        }
      } catch {
        // 断了、出错：隔一会儿再问
      }
      own?.close();
      own = undefined;
      if (gone) return;
      if (supported) timer = window.setTimeout(() => void round(), RETRY);
      else told.current.none?.();
    };
    void round();
    return () => {
      gone = true;
      stop();
      window.clearTimeout(timer);
    };
  }, [JSON.stringify(ask), generation.value]);
}

// ---------- 小件 ----------

const per = (part: number | null | undefined) => (part == null ? "—" : `${part}%`);

/** 一条：名称、横条、（百分比）、用了多少。`wide` 时单列一栏百分比，不然写在提示里。 */
function Bar(props: { part: Part; label: string; meter?: Meter | null; percent?: number | null; value?: string; wide?: boolean; mono?: boolean; tip?: string }) {
  const { label, meter, wide } = props;
  const part = props.percent ?? meter?.percent ?? null;
  const value = props.value ?? (meter?.size || (wide ? "" : "—"));
  const tip = props.tip ?? (!wide && part !== null ? tf("{name} 已用 {n}%", { name: label, n: part }) : undefined);
  return (
    <div class={`ldr hi-bar p-${props.part} ${meter?.high ? "warn" : ""}`} title={tip}>
      <span class={`ldl ${props.mono ? "mono" : ""}`} title={label}>
        {label}
      </span>
      <span class="ldbar">
        <i style={{ width: `${part ?? 0}%` }} />
      </span>
      {wide && <span class="hi-pc">{per(part)}</span>}
      <span class="ldv">{value}</span>
    </div>
  );
}

/** 某一刻的 CPU 占用：收到的时刻（毫秒）、百分之几 */
type Sample = [at: number, percent: number];

/** 曲线画多久的 */
const SPAN = 5 * 60_000;
/** 隔这么久没来的断开画 */
const GAP = 12_000;

/** 接上新来的一份，太久以前的丢掉。 */
function keep(past: Sample[], percent: number | null): Sample[] {
  if (percent === null) return past;
  const now = Date.now();
  return [...past.filter(([at]) => now - at <= SPAN), [now, percent]];
}

/** CPU 曲线：最近 5 分钟，右边是现在，横轴照收到的时刻。`marks`：带刻度，指着看某一刻。 */
function Curve(props: { past: Sample[]; marks?: boolean }) {
  const { past, marks } = props;
  const [aim, setAim] = useState<number | null>(null);
  const end = past.length > 0 ? past[past.length - 1][0] : 0;
  const x = (at: number) => 300 - ((end - at) / SPAN) * 300;
  const runs: Sample[][] = [];
  for (const one of past) {
    const run = runs[runs.length - 1];
    if (run && one[0] - run[run.length - 1][0] <= GAP) run.push(one);
    else runs.push([one]);
  }
  const line = (run: Sample[]) => run.map(([at, part]) => `${x(at).toFixed(1)},${(100 - part).toFixed(1)}`).join(" L");
  const drawn = runs.filter((run) => run.length > 1);
  // 指着的那一刻最近的一份
  const wanted = aim === null ? null : end - (1 - aim) * SPAN;
  const near = wanted === null ? undefined : past.reduce<Sample | undefined>((best, one) => (!best || Math.abs(one[0] - wanted) < Math.abs(best[0] - wanted) ? one : best), undefined);
  const hit = near && wanted !== null && Math.abs(near[0] - wanted) <= GAP / 2 ? near : undefined;
  const ago = hit ? Math.round((end - hit[0]) / 1000) : 0;
  const when = ago === 0 ? t("现在") : ago < 60 ? tf("{n} 秒前", { n: ago }) : tf("{m} 分 {s} 秒前", { m: Math.floor(ago / 60), s: ago % 60 });
  const left = hit ? x(hit[0]) / 3 : 0;
  return (
    <div
      class={`hi-plot ${marks ? "big" : ""}`}
      title={marks ? undefined : t("最近 5 分钟")}
      onPointerMove={(event) => {
        if (!marks) return;
        const box = event.currentTarget.getBoundingClientRect();
        setAim(Math.min(1, Math.max(0, (event.clientX - box.left) / box.width)));
      }}
      onPointerLeave={() => setAim(null)}
    >
      {marks && <span class="hi-y">100%</span>}
      {marks && <span class="hi-y half">50%</span>}
      <svg viewBox="0 0 300 100" preserveAspectRatio="none" role="img" aria-label={t("最近 5 分钟的 CPU 占用")}>
        {drawn.map((run) => (
          <path key={`a${run[0][0]}`} class="hi-area" d={`M${x(run[0][0]).toFixed(1)},100 L${line(run)} L${x(run[run.length - 1][0]).toFixed(1)},100 Z`} />
        ))}
        {drawn.map((run) => (
          <path key={`l${run[0][0]}`} class="hi-line" d={`M${line(run)}`} />
        ))}
      </svg>
      {hit && <i class="hi-cross" style={{ left: `${left}%` }} />}
      {hit && (
        <span class="hi-tip" style={left > 60 ? { right: `${100 - left}%` } : { left: `${left}%` }}>
          {hit[1]}% · {when}
        </span>
      )}
    </div>
  );
}

/** 网速：下行、上行。 */
function Flow(props: { info: InfoView | null }) {
  return (
    <span class="hi-net">
      <span title={t("下行")}>
        <Icon name="arrowDownToLine" />
        <i>{props.info?.down || "—"}</i>
      </span>
      <span title={t("上行")}>
        <Icon name="arrowUpFromLine" />
        <i>{props.info?.up || "—"}</i>
      </span>
    </span>
  );
}

type By = "cpu" | "mem";

function BySeg(props: { by: By; onChange: (by: By) => void }) {
  const one = (by: By, text: string) => (
    <button class={props.by === by ? "on" : ""} onClick={() => props.onChange(by)}>
      {text}
    </button>
  );
  return (
    <span class="seg">
      {one("cpu", "CPU")}
      {one("mem", t("内存"))}
    </span>
  );
}

/** 占用最多的几个进程；还没读到时占着位置。`pid`：放得下时才有这一列。 */
function Processes(props: { info: InfoView | null; by: By; pid?: boolean }) {
  const rows: (ProcessRow | null)[] = props.info ? (props.by === "cpu" ? props.info.by_cpu : props.info.by_mem) : Array(5).fill(null);
  return (
    <div class={`hi-procs ${props.pid ? "pid" : ""}`}>
      {props.pid && (
        <div class="hi-proc h">
          <span class="nm">{t("名称")}</span>
          <span>PID</span>
          <span>CPU</span>
          <span>{t("内存")}</span>
        </div>
      )}
      {rows.map((row, index) => (
        <div key={row?.pid ?? index} class="hi-proc">
          <span class="nm" title={row?.name}>
            {row?.name}
          </span>
          {props.pid && <span>{row?.pid}</span>}
          <span class={props.by === "cpu" ? "on" : ""}>{row?.cpu}</span>
          <span class={props.by === "mem" ? "on" : ""}>{row?.mem}</span>
        </div>
      ))}
    </div>
  );
}

// ---------- 概览 ----------

function Tile(props: { class?: string; head: ComponentChildren; children?: ComponentChildren }) {
  return (
    <section class={`hi-tile ${props.class ?? ""}`}>
      <header>{props.head}</header>
      {props.children}
    </section>
  );
}

/** 「管理此主机 › 概览」：约 2 秒一份，离开就停。 */
export function OverviewSection() {
  void lang.value;
  const live = link.value.phase === "live";
  const page = useRef<HTMLDivElement>(null);
  const seen = useSeen(page);
  const [sample, setSample] = useState<string | null>(null);
  const [past, setPast] = useState<Sample[]>([]);
  const [by, setBy] = useState<By>("cpu");
  useWatch(seen && live ? { method: "system.watch", params: {} } : null, (text) => {
    setSample(text);
    setPast((old) => keep(old, (JSON.parse(system_view(text, "")) as InfoView).cpu));
  });
  const info = sample ? (JSON.parse(system_view(sample, hostName())) as InfoView) : null;
  // 分区名长短不一：各条从同一处开始
  const label = Math.min(120, Math.max(40, Math.max(0, ...(info?.disks ?? []).map((one) => one.name.length)) * 8));
  return (
    <PrefPage title={t("概览")} note={live ? (info ? info.system.join(" · ") : t("正在读取…")) : undefined} back="/manage" wide box={page}>
      {!live ? (
        <Lead>{t("主机未连接")}</Lead>
      ) : (
        <div class="hi-tiles">
          <Tile
            class="cpu"
            head={
              <>
                <b>CPU</b>
                <small title={info?.cpu_model}>{info?.cpu_model}</small>
                <span class="hi-big">{per(info?.cpu)}</span>
              </>
            }
          >
            <Curve past={past} marks />
            {info && info.load.length > 0 && (
              <div class="hi-load" title={t("最近 1、5、15 分钟")}>
                <span>{t("平均负载")}</span>
                {info.load.map((one, index) => (
                  <i key={index}>{one}</i>
                ))}
              </div>
            )}
          </Tile>
          <Tile class="mem" head={<b>{t("内存")}</b>}>
            <Bar part="mem" label={t("已用")} meter={info?.mem} wide />
            {info?.swap && <Bar part="mem" label={info.swap.name} meter={info.swap} wide />}
          </Tile>
          <Tile
            class="flow"
            head={
              <>
                <b>{t("网络")}</b>
                <Flow info={info} />
              </>
            }
          />
          <Tile class={`disk ${info?.gpus.length ? "" : "last"}`} head={<b>{t("磁盘")}</b>}>
            <div style={{ "--lab": `${label}px` }}>
              {info ? info.disks.map((one) => <Bar part="disk" key={one.name} label={one.name} meter={one} wide mono />) : <Bar part="disk" label="" wide />}
            </div>
          </Tile>
          {info?.gpus.map((gpu, index) => (
            <Tile
              key={index}
              class="gpu"
              head={
                <>
                  <b>{t("显卡")}</b>
                  <small title={gpu.name}>{gpu.name}</small>
                  <span class="hi-deg">{gpu.temp}</span>
                </>
              }
            >
              <Bar part="gpu" label={t("占用")} percent={gpu.percent} wide />
              <Bar part="gpu" label={gpu.mem.name} meter={gpu.mem} wide />
            </Tile>
          ))}
          <Tile
            class="top"
            head={
              <>
                <b>{t("占用最多的进程")}</b>
                <BySeg by={by} onChange={setBy} />
              </>
            }
          >
            <Processes info={info} by={by} pid />
          </Tile>
        </div>
      )}
    </PrefPage>
  );
}

// ---------- SSH 主机的「负载」 ----------

/** 主机 `host` 的「负载」，约 3 秒一份。读不出来（不是 Linux）的不显示；第一份没到时先占着位置。一台一个
 *  （`key` 写主机）。 */
export function HostLoad(props: { host: string }) {
  void lang.value;
  const box = useRef<HTMLDivElement>(null);
  const seen = useSeen(box);
  const [sample, setSample] = useState<string | null>(null);
  const [past, setPast] = useState<Sample[]>([]);
  const [none, setNone] = useState(false);
  const [open, setOpen] = useState(false);
  const [by, setBy] = useState<By>("cpu");
  useWatch(
    seen && !none ? { method: "ssh.load", params: { host: props.host, top: open } } : null,
    (text) => {
      setSample(text);
      setPast((old) => keep(old, (JSON.parse(system_view(text, "")) as InfoView).cpu));
    },
    () => setNone(true),
  );
  if (none) return null;
  const info = sample ? (JSON.parse(system_view(sample, "")) as InfoView) : null;
  return (
    <div class="hi-ssh" ref={box}>
      <h5>
        <span>{t("负载")}</span>
        <small title={info?.brief}>{info?.brief}</small>
      </h5>
      <Bar part="cpu" label="CPU" percent={info?.cpu} value={per(info?.cpu)} tip={info?.cpu_model} />
      <Curve past={past} />
      <Bar part="mem" label={t("内存")} meter={info?.mem} />
      {info?.swap && <Bar part="mem" label={info.swap.name} meter={info.swap} />}
      {info && info.disks.length > 1 ? (
        info.disks.map((one) => <Bar part="disk" key={one.name} label={one.name} meter={one} mono />)
      ) : (
        <Bar part="disk" label={t("磁盘")} meter={info?.disks[0]} />
      )}
      <div class="ldr">
        <span class="ldl">{t("网络")}</span>
        <Flow info={info} />
      </div>
      <div class="hi-foldr">
        <button class="hi-fold" onClick={() => setOpen(!open)}>
          <Icon name={open ? "down" : "right"} />
          {t("占用最多的进程")}
        </button>
        {open && <BySeg by={by} onChange={setBy} />}
      </div>
      {open && <Processes info={info?.by_mem.length ? info : null} by={by} />}
    </div>
  );
}

// ---------- 标题栏的占用、主机菜单里的 ----------

/** 登录的那台名单里各台的一份（带正看着的这台）。标题栏显示着时才有。 */
const seen = signal<HostsView | null>(null);
/** 主机菜单开着几处：没连着的也去连 */
const looking = signal(0);

/** 其他主机上快满了的，一句一条。 */
export const farHeavy = computed<string[]>(() => seen.value?.far ?? []);

const known = (chain: string) => seen.value?.hosts.find((one) => one.host === chain);

/** 三根竖条的内容：CPU 忽高忽低，不换颜色。 */
function cells(info: InfoView): { part: Part; name: string; percent: number | null; high: boolean }[] {
  return [
    { part: "cpu", name: "CPU", percent: info.cpu, high: false },
    { part: "mem", name: t("内存"), percent: info.mem.percent, high: info.mem.high },
    { part: "disk", name: t("磁盘"), percent: info.disk?.percent ?? null, high: info.disk?.high ?? false },
  ];
}

const loadText = (info: InfoView) => cells(info).map((one) => `${one.name} ${per(one.percent)}`).join("　");

/** 主机菜单一行的右边：占用；正在连的是筷子，连不上的是断开的图标。`link` 是这个窗口自己知道的连接状态。 */
export function HostGauge(props: { chain: string; state: "ok" | "bad" | "busy" | "off" }) {
  useEffect(() => {
    looking.value++;
    return () => void looking.value--;
  }, []);
  const one = known(props.chain);
  if (one?.info && one.on) {
    return (
      <span class="gau" title={loadText(one.info)}>
        {cells(one.info).map((cell) => (
          <LoadBar key={cell.name} part={cell.part} percent={cell.percent} high={cell.high} />
        ))}
      </span>
    );
  }
  if (props.state === "busy" || one?.dot === "busy") return <i class="spin gau" />;
  if (one?.on || props.state === "ok") return <span class="gau" />;
  return <Icon name="cloudOff" class={`gau ${props.state === "bad" ? "bad" : ""}`} />;
}

/** 主机菜单一行名称下面的一句：连着的写系统，别的写状态、连不上的原因。`way` 是接入方式的名字（SSH 的不写）。 */
export function HostSay(props: { chain: string; state: string; live: boolean; way: string }) {
  const one = known(props.chain);
  const text = one?.on ? one.info?.system[0] : one?.dot === "busy" ? one.state : one?.why || (props.live ? "" : props.state);
  return <>{[props.way, text].filter(Boolean).join(" · ") || props.state}</>;
}

/** 标题栏右边：正看着的主机的 CPU、内存和用得最满的磁盘。窄了只留竖条。点开是 [`HostNow`]。 */
export function HostLoadButton() {
  void lang.value;
  const live = link.value.phase === "live";
  // 登录的那台能不能问：看的就是它时握手说过，不是它时连上才知道
  const usable = live && (Boolean(via) || can("system"));
  const [front, setFront] = useState(!document.hidden);
  useEffect(() => {
    const tell = () => setFront(!document.hidden);
    document.addEventListener("visibilitychange", tell);
    return () => document.removeEventListener("visibilitychange", tell);
  }, []);
  const params = { hosts: looking.value > 0 ? "all" : "linked" };
  useWatch(usable && front ? { method: "system.watch", params, home: true } : null, (text) => (seen.value = JSON.parse(system_hosts(text, via)) as HostsView));
  const info = usable ? known(via)?.info : undefined;
  if (!info) return null;
  return (
    <Popup
      class="p-now"
      button={(open, toggle) => (
        <button class={`load ${open ? "on" : ""}`} aria-label={`${hostName()}　${loadText(info)}`} title={open ? undefined : loadText(info)} onClick={toggle}>
          {cells(info).map((one) => (
            <span key={one.name} class={one.high ? "high" : ""}>
              <LoadBar part={one.part} percent={one.percent} high={one.high} />
              <b>{per(one.percent)}</b>
            </span>
          ))}
        </button>
      )}
    >
      {(close) => <HostNow first={info} close={close} />}
    </Popup>
  );
}

/** 点开：只看当前主机，约 2 秒一份。 */
function HostNow(props: { first: InfoView; close: () => void }) {
  const [sample, setSample] = useState<string | null>(null);
  const [by, setBy] = useState<By>("cpu");
  useWatch(can("system") ? { method: "system.watch", params: {} } : null, setSample);
  const info = sample ? (JSON.parse(system_view(sample, hostName())) as InfoView) : props.first;
  const disks = info.disks.map((disk) => `${disk.name}　${disk.pair}　${per(disk.percent)}`).join("\n");
  const line = (part: Part, name: string, percent: number | null, more: string, high = false, tip?: string) => (
    <div class={`kvb p-${part}`} title={tip}>
      <span>{name}</span>
      <i class="kbar">
        <i class={high ? "near" : ""} style={{ width: `${percent ?? 0}%` }} />
      </i>
      <em class={high ? "wait" : ""}>{per(percent)}</em>
      <small>{more}</small>
    </div>
  );
  return (
    <>
      <h4>
        <span>{hostName()}</span>
        <small title={info.brief}>{info.brief}</small>
      </h4>
      {narrow.value && <ClockRows />}
      <div class="kvs">
        {line("cpu", "CPU", info.cpu, info.cores, false, info.cpu_model)}
        {line("mem", t("内存"), info.mem.percent, info.mem.pair, info.mem.high)}
        {info.disk && line("disk", t("磁盘"), info.disk.percent, info.disk.pair, info.disk.high, disks)}
        {info.gpus.map((gpu) => line("gpu", t("显卡"), gpu.percent, gpu.mem.pair, false, [gpu.name, gpu.temp].filter(Boolean).join("　")))}
      </div>
      <div class="kv2">
        <span>{t("网络")}</span>
        <em>
          {t("下行")} {info.down || "—"}　{t("上行")} {info.up || "—"}
        </em>
      </div>
      {info.load.length > 0 && (
        <div class="kv2" title={t("最近 1、5、15 分钟")}>
          <span>{t("平均负载")}</span>
          <em>{info.load.join("　")}</em>
        </div>
      )}
      <h5>
        {t("占用最多的进程")}
        <BySeg by={by} onChange={setBy} />
      </h5>
      <Processes info={info.by_cpu.length > 0 ? info : null} by={by} />
      <button
        class="mi"
        onClick={() => {
          props.close();
          go("/manage/overview");
        }}
      >
        <span class="mt">{t("概览")}</span>
        <Icon name="right" class="more" />
      </button>
    </>
  );
}
