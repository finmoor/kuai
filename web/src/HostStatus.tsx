// 标题栏右边的时间和占用（同电脑版 host_status.rs）：一个按钮，正看着的主机的占用是三根竖条，后面是我的时间；内存、磁盘快满时写出来。
// 点开是两栏：左边我的时间、各台主机，右边选中那台的占用、网络和占用最多的进程。各台的数由登录的那台 kuaid 去问。
import { useEffect, useState } from "preact/hooks";
import { host_times, net_trend } from "./core/fr_web";
import { myClock, minute, seconds } from "./HostClock";
import { BySeg, type By, cells, hostsRaw, type InfoView, infoOf, knownHost, loadText, looking, per, Processes, type HostView, useHosts, useWatch } from "./HostInfo";
import { Icon } from "./icons";
import { lang, t, tf } from "./i18n";
import { Bar as LoadBar, type Part } from "./marks";
import { can, go, hostName, link, switchHost, via } from "./state";
import { Popup } from "./ui";
import { turned } from "./zone";
import "./status.css";

/** 一台主机的时间（`fr_front::clock::HostTime`） */
interface HostTime {
  time: string;
  /** 和我这边不是同一天的写「昨天」「明天」 */
  off: string;
  place: string;
  same: boolean;
}

/** 走势记多少份（约一分钟） */
const KEPT = 31;

export function HostStatus() {
  void lang.value;
  const now = myClock();
  const usable = useHosts();
  const info = usable ? knownHost(via)?.info : undefined;
  const hot = info ? cells(info).filter((one) => one.high) : [];
  const tip = [`${now.time} ${now.zone}`, ...(info ? [loadText(info)] : [])].join("\n");
  const solo = (hostsRaw.value?.hosts.length ?? 0) < 2;
  return (
    <Popup
      class={`p-status ${solo ? "solo" : ""}`}
      button={(open, toggle) => (
        <button class={`load hs ${info ? "" : "bare"} ${open ? "on" : ""}`} aria-label={tip} title={open ? undefined : tip} onClick={toggle}>
          {hot.map((one) => (
            <b key={one.name} class="high">
              {one.name} {per(one.percent)}
            </b>
          ))}
          {info && (
            <span class="hsb">
              {cells(info).map((one) => (
                <LoadBar key={one.name} part={one.part} percent={one.percent} high={one.high} />
              ))}
            </span>
          )}
          <span class="hst">{now.time}</span>
        </button>
      )}
    >
      {(close) => <Pop solo={solo} close={close} />}
    </Popup>
  );
}

function Pop(props: { solo: boolean; close: () => void }) {
  const [one, setOne] = useState(via);
  // 开着时没连着的也去连
  useEffect(() => {
    looking.value++;
    return () => void looking.value--;
  }, []);
  void [minute.value, turned.value, lang.value];
  const all = hostsRaw.value;
  const times = all ? (JSON.parse(host_times(all.text, via, seconds())) as Record<string, HostTime>) : {};
  const now = myClock();
  // 只有一台、时间也和我的一样：不列
  const listed = !props.solo || all?.hosts.some((chain) => times[chain] && !times[chain].same);
  return (
    <>
      <div class="hs-left">
        <div class="hs-mine">
          <b>{now.time}</b>
          <span>
            <em>{now.day}</em>
            <button
              title={t("更改时区")}
              onClick={() => {
                props.close();
                go("/settings/general");
              }}
            >
              {now.zone}
              <Icon name="right" />
            </button>
          </span>
        </div>
        {listed && (
          <div class="hs-list">
            {all?.hosts.map((chain) => {
              const host = knownHost(chain);
              return host && <Row key={chain} host={host} time={times[chain]} on={one === chain} pick={() => setOne(chain)} />;
            })}
          </div>
        )}
      </div>
      <Detail key={one} chain={one} close={props.close} />
    </>
  );
}

/** 登录的那台叫「本机」只在电脑版上：网页上照它的名字。正看着的照标题栏上的。 */
const called = (chain: string, host?: HostView) => (chain === via ? hostName() : host?.name || chain);

function Row(props: { host: HostView; time?: HostTime; on: boolean; pick: () => void }) {
  const { host } = props;
  const time = host.on ? props.time : undefined;
  return (
    <button class={`hs-row ${props.on ? "on" : ""} ${host.on ? "" : "faint"}`} aria-pressed={props.on} onClick={props.pick}>
      <span class="nm">
        <b title={called(host.host, host)}>{called(host.host, host)}</b>
        <small>{time ? time.place : host.on ? "" : host.state}</small>
      </span>
      {time && (
        <span class={`tm ${time.same ? "same" : ""}`}>
          <b>{time.time}</b>
          {time.off && <small>{time.off}</small>}
        </span>
      )}
      {host.on ? (
        <span class="gau">{host.info && cells(host.info).map((one) => <LoadBar key={one.name} part={one.part} percent={one.percent} high={one.high} />)}</span>
      ) : host.dot === "busy" ? (
        <i class="spin gau" />
      ) : (
        <Icon name="cloudOff" class="gau" />
      )}
    </button>
  );
}

interface Net {
  down: number;
  up: number;
}

/** 右边：约 2 秒一份，关上、换一台就停；走势从打开时开始记。 */
function Detail(props: { chain: string; close: () => void }) {
  const { chain } = props;
  const [sample, setSample] = useState<string | null>(null);
  const [nets, setNets] = useState<Net[]>([]);
  const [lag, setLag] = useState<number | null>(null);
  const [by, setBy] = useState<By>("cpu");
  const [again, setAgain] = useState(0);
  const [bad, setBad] = useState("");
  const [busy, setBusy] = useState(false);
  // 看着的这台太旧，给不出占用
  const stale = chain === via && link.value.phase === "live" && !can("system");
  useWatch(
    stale ? null : { method: "system.watch", params: {}, on: chain, again },
    (text) => {
      const { net } = JSON.parse(text) as { net?: Net };
      if (net) setNets((old) => [...old, net].slice(-KEPT));
      setSample(text);
      setBusy(false);
    },
    {
      lag: setLag,
      lost: (why) => {
        setSample(null);
        setBad(why);
        setBusy(false);
      },
    },
  );
  const row = knownHost(chain);
  // 停用的、太旧的再连也没有数
  const barred = stale || (row && !row.on && (row.disabled || row.state === t("需要更新 Kuai")));
  const state = stale ? t("需要更新 Kuai") : row?.state;
  const on = !stale && (Boolean(sample) || (row?.on ?? (chain === via && link.value.phase === "live")));
  const name = called(chain, row);
  const info = sample ? infoOf(sample, name) : row?.info;
  const over = () => {
    props.close();
    if (chain === via) go("/manage/overview");
    else void switchHost(chain, name, "/manage/overview");
  };
  return (
    <div class="hs-one">
      <header>
        <b>{name}</b>
        <small title={on ? info?.brief : undefined}>{on ? info?.brief : (state ?? t("未连接"))}</small>
        {on && (
          <button onClick={over}>
            {t("概览")}
            <Icon name="right" />
          </button>
        )}
      </header>
      {on ? (
        <Now info={info} nets={nets} lag={lag} by={by} setBy={setBy} />
      ) : (
        <div class="hs-off">
          <Icon name="cloudOff" />
          <span>{row?.why || (barred ? state : bad || t("连接后显示占用、网络和进程"))}</span>
          {!barred && (
            <button
              class="btn sm"
              disabled={busy || row?.dot === "busy"}
              onClick={() => {
                setBusy(true);
                setAgain(again + 1);
              }}
            >
              {(busy || row?.dot === "busy") && <i class="spin" />}
              {t("重新连接")}
            </button>
          )}
        </div>
      )}
    </div>
  );
}

function Now(props: { info?: InfoView | null; nets: Net[]; lag: number | null; by: By; setBy: (by: By) => void }) {
  const { info, nets, lag, by } = props;
  const line = (part: Part, name: string, percent: number | null | undefined, more: string, high = false, tip?: string) => (
    <div class={`kvb p-${part}`} title={tip}>
      <span>{name}</span>
      <i class="kbar">
        <i class={high ? "near" : ""} style={{ width: `${percent ?? 0}%` }} />
      </i>
      <em class={high ? "wait" : ""}>{per(percent)}</em>
      <small>{more}</small>
    </div>
  );
  const disks = info?.disks.map((disk) => `${disk.name}　${disk.pair}　${per(disk.percent)}`).join("\n");
  return (
    <>
      {line("cpu", "CPU", info?.cpu, info?.cores ?? "", false, info?.cpu_model)}
      {line("mem", t("内存"), info?.mem.percent, info?.mem.pair ?? "", info?.mem.high)}
      {line("disk", t("磁盘"), info?.disk?.percent, info?.disk?.pair ?? "", info?.disk?.high, disks)}
      {info?.gpus.map((gpu) => line("gpu", t("显卡"), gpu.percent, [gpu.mem.pair, gpu.temp].filter(Boolean).join("　"), false, gpu.name))}
      {info && info.load.length > 0 && (
        <div class="kv2" title={t("最近 1、5、15 分钟")}>
          <span>{t("平均负载")}</span>
          <em>{info.load.join("　")}</em>
        </div>
      )}
      <h5>
        {t("网络")}
        {lag !== null && <small>{tf("延迟 {n} ms", { n: Math.max(1, Math.round(lag)) })}</small>}
      </h5>
      <div class="hs-flows">
        <Trend part="cpu" icon="arrowDownToLine" name={t("下行")} rate={info?.down} points={nets.map((one) => one.down)} />
        <Trend part="mem" icon="arrowUpFromLine" name={t("上行")} rate={info?.up} points={nets.map((one) => one.up)} />
      </div>
      <h5>
        {t("占用最多的进程")}
        <BySeg by={by} onChange={props.setBy} />
      </h5>
      <Processes info={info?.by_cpu.length ? info : null} by={by} />
    </>
  );
}

/** 网速和最近一分钟的走势。 */
function Trend(props: { part: Part; icon: string; name: string; rate?: string; points: number[] }) {
  const points = JSON.parse(net_trend(Float64Array.from(props.points), KEPT)) as [number, number][];
  const line = points.map(([x, y]) => `${(x * 100).toFixed(1)},${(2 + y * 29).toFixed(1)}`).join(" ");
  return (
    <div class={`hs-flow p-${props.part}`}>
      <span>
        <Icon name={props.icon} />
        {props.name}
      </span>
      <b>{props.rate || "—"}</b>
      {points.length > 1 && (
        <svg viewBox="0 0 100 32" preserveAspectRatio="none" aria-hidden="true">
          <polygon points={`${(points[0][0] * 100).toFixed(1)},32 ${line} 100,32`} />
          <polyline points={line} />
        </svg>
      )}
    </div>
  );
}
