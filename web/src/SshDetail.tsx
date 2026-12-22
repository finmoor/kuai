// SSH 终端右边的详情（同电脑版 fr-ssh/src/ssh/detail.rs）：地址、发起连接、跳板机、连了多久，负载，经这台的
// 端口转发（可直接开关），断开连接。转发一段主机页的详情也用。
import { uptime_text } from "./core/fr_web";
import { HostLoad } from "./HostInfo";
import { Icon } from "./icons";
import { t } from "./i18n";
import * as S from "./sshState";
import { forwardFor, forwardLight, forwardsOf, hopsText, toggleForward, useForwardStates } from "./SshTools";
import { go, tick } from "./state";
import { Switch } from "./ui";

const copy = (text: string) => void navigator.clipboard?.writeText(text);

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
        <HostLoad key={row.host} host={row.host} />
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
