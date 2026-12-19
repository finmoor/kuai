// SSH 终端右边的详情（同电脑版 fr-ssh/src/ssh/detail.rs）：地址、发起连接、跳板机、连了多久，负载，经这台的
// 端口转发（可直接开关），断开连接。负载和转发两段主机页的详情也用。
import { useEffect, useState } from "preact/hooks";
import { uptime_text } from "./core/fr_web";
import { sizeText } from "./filesState";
import { Icon } from "./icons";
import { t } from "./i18n";
import * as S from "./sshState";
import { forwardFor, forwardLight, forwardsOf, hopsText, toggleForward, useForwardStates } from "./SshTools";
import { connection, generation, go, tick } from "./state";
import { Switch } from "./ui";

interface Load {
  cpu?: number | null;
  mem_total: number;
  mem_used: number;
  disk_total: number;
  disk_used: number;
}

/** 断了、出错以后多久再盯（毫秒）。 */
const RETRY = 15000;

const copy = (text: string) => void navigator.clipboard?.writeText(text);

/** 占了百分之几，向下取整（同电脑版）。 */
function percent(used: number, total: number): number | null {
  return total > 0 ? Math.floor((Math.min(used, total) * 100) / total) : null;
}

/** 「负载」：主机 `host` 的 CPU、内存、磁盘，约每 3 秒一份。读不出来（不是 Linux）的不显示。 */
export function HostLoad(props: { host: string }) {
  const [load, setLoad] = useState<Load | null>(null);
  const [none, setNone] = useState(false);
  const round = generation.value;
  useEffect(() => {
    setLoad(null);
    setNone(false);
    let gone = false;
    let stop = () => undefined as void;
    let timer = 0;
    const watch = () => {
      const live = connection();
      if (!live || gone) return;
      let seen = false;
      const stream = live.stream("ssh.load", { host: props.host }, (head) => {
        const sample = head.result as Load | undefined;
        if (!sample || !("mem_total" in sample)) return;
        seen = true;
        setNone(false);
        setLoad(sample);
      });
      stop = () => stream.cancel();
      stream.done.then(
        ({ head }) => {
          if (gone) return;
          // 正常结束、一份都没来：这台报不出负载，不再试
          const supported = (head.result as { supported?: boolean } | undefined)?.supported;
          if (!seen && supported === false) return setNone(true);
          setNone(!seen);
          timer = window.setTimeout(watch, RETRY);
        },
        () => {
          if (gone) return;
          setNone(!seen);
          timer = window.setTimeout(watch, RETRY);
        },
      );
    };
    watch();
    return () => {
      gone = true;
      stop();
      window.clearTimeout(timer);
    };
  }, [props.host, round]);
  // 第一份没到时先画破折号（同电脑版）
  if (none) return null;
  const share = (part: number | null | undefined) => (part == null ? "—" : `${Math.floor(part)}%`);
  const memory = load ? percent(load.mem_used, load.mem_total) : null;
  const disk = load ? percent(load.disk_used, load.disk_total) : null;
  const row = (label: string, part: number | null | undefined, value: string) => (
    <div class="ldr">
      <span class="ldl">{label}</span>
      <span class="ldbar">
        <i style={{ width: `${part ?? 0}%` }} />
      </span>
      <span class="ldv">{value}</span>
    </div>
  );
  return (
    <div class="ldbox">
      <h5>{t("负载")}</h5>
      {row("CPU", load?.cpu, share(load?.cpu))}
      {row(t("内存"), memory, load && load.mem_total > 0 ? `${sizeText(load.mem_used)} / ${sizeText(load.mem_total)}` : "—")}
      {row(t("磁盘"), disk, share(disk))}
    </div>
  );
}

/** 转发的规则：端口 → 目标，动态的写 SOCKS5（同电脑版 `rule`）。 */
function rule(row: { kind: string; port: number; target: string }): string {
  return row.kind === "dynamic" ? `${row.port} SOCKS5` : `${row.port} → ${row.target}`;
}

/** 「端口转发」：经主机 `host` 的各条，可直接开关；「添加端口转发」到转发页、预选这台。 */
export function HostForwards(props: { host: string }) {
  void tick.value;
  useForwardStates();
  const rows = forwardsOf(props.host);
  return (
    <div class="fwbox">
      <h5>{t("端口转发")}</h5>
      {rows.map((row) => {
        const now = forwardLight(row);
        return (
          <div key={row.id} class="fwr">
            <span class="fwk">{row.kind_name}</span>
            {/* 正文写规则（等宽），起的名字和经过的几台在提示里（同电脑版） */}
            <span class="fwt" title={`${row.name.trim() || rule(row)}\n${hopsText(row.hops)}`}>
              {rule(row)}
            </span>
            <span class={`fws ${now.tone}`} title={now.text}>
              {now.tone === "ok" && <i class="sd" />}
              {now.tone === "bad" && <i class="sd bad" />}
              {now.tone === "ing" && <i class="spin sm" />}
            </span>
            {row.client ? (
              <span class="sw off" title={t("此转发监听在打开它的电脑上，只能在该电脑的 Kuai 中开始")} />
            ) : (
              <Switch on={row.on} label={row.label} onChange={(on) => void toggleForward(row, on)} />
            )}
          </div>
        );
      })}
      <button
        class="fwadd"
        onClick={() => {
          forwardFor.value = props.host;
          go("/ssh/forwards");
        }}
      >
        <Icon name="plus" />
        {t("添加端口转发")}
      </button>
    </div>
  );
}

/** 终端右边的详情。`since`：连上的时刻（Unix 秒）。 */
export function TermDetail(props: { page: S.TermPage; row: S.TermRow; since?: number }) {
  void tick.value;
  const { page, row } = props;
  const detail = S.detail(row.host);
  const stops = detail?.stops ?? [];
  const jumps = stops.slice(1, -1);
  const lasted = props.since ? uptime_text(Date.now() / 1000 - props.since) : null;
  const info = (icon: string, label: string, value?: string | null) => (
    <div class="dti">
      <Icon name={icon} />
      <span class="dtl">{label}</span>
      {value && (
        <b class="dtv" title={value}>
          {value}
        </b>
      )}
    </div>
  );
  return (
    <aside class="tdet">
      <div class="dts">
        <div class="dti">
          <Icon name="server" />
          <span class="dtl mono" title={page.address}>
            {page.address}
          </span>
          <button class="ib" title={t("复制")} onClick={() => copy(page.address)}>
            <Icon name="copy" />
          </button>
        </div>
        {stops[0] && info("monitor", t("发起连接"), stops[0])}
        {jumps.length > 0 && info("corner", t("跳板机"), jumps.join(t("、")))}
        {lasted && info("clock", t("已连接"), lasted)}
      </div>
      <div class="dts">
        <HostLoad host={row.host} />
      </div>
      <div class="dts">
        <HostForwards host={row.host} />
      </div>
      <div class="dts">
        <button class="dta dgr" onClick={() => void S.endTerm(row, page.name)}>
          <Icon name="x" />
          {t("断开连接")}
        </button>
      </div>
    </aside>
  );
}
