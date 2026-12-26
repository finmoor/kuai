// 打开着的终端、网页右边的详情（同电脑版 fr-ssh/src/ssh/detail.rs）：断开连接，地址、发起连接、跳板机、连了多久，
// 负载，经这台的端口转发（可直接开关）。转发一段主机页的详情也用。
import { uptime_text } from "./core/fr_web";
import { HostLoad } from "./HostInfo";
import { Icon } from "./icons";
import { t } from "./i18n";
import { Facts, Head } from "./lay";
import * as S from "./sshState";
import { forwardFor, forwardLight, forwardsOf, hopsText, toggleForward, useForwardStates } from "./SshTools";
import { go, tick } from "./state";
import { copyText, Switch } from "./ui";

/** 转发的规则：端口 → 目标，动态的写 SOCKS5（同电脑版 `rule`）。 */
function rule(row: { kind: string; port: number; target: string }): string {
  return row.kind === "dynamic" ? `${row.port} SOCKS5` : `${row.port} → ${row.target}`;
}

/** 「端口转发」：经主机 `host` 的各条，可直接开关；「添加端口转发…」到转发页、预选这台。 */
export function HostForwards(props: { host: string }) {
  void tick.value;
  useForwardStates();
  const rows = forwardsOf(props.host);
  return (
    <>
      <Head text={t("端口转发")} count={rows.length || undefined} />
      {rows.map((row) => {
        const now = forwardLight(row);
        return (
          <div key={row.id} class="fwr">
            {/* 起了名的写名称，后面淡色的写怎么转；经过的几台在提示里 */}
            {row.name.trim() && <b>{row.name}</b>}
            <span class="fwt" title={`${row.name.trim() || rule(row)}\n${hopsText(row.hops)}`}>
              {rule(row)}
            </span>
            {/* 实际连上没有：连着的、没开的不标 */}
            {now.tone === "bad" && <i class="sd bad" title={now.text} />}
            {now.tone === "ing" && <i class="spin sm" title={now.text} />}
            {row.client ? (
              <span class="sw off" title={t("此转发监听在打开它的电脑上，只能在该电脑的 Kuai 中开始")} />
            ) : (
              <Switch small on={row.on} label={row.label} onChange={(on) => void toggleForward(row, on)} />
            )}
          </div>
        );
      })}
      <div class="fwr">
        <button
          class="lk"
          onClick={() => {
            forwardFor.value = props.host;
            go("/ssh/forwards");
          }}
        >
          {t("添加端口转发…")}
        </button>
      </div>
    </>
  );
}

/** 打开着的右边的详情。`since`：连上的时刻（Unix 秒）；`lost`：断开了、网页还在的，断开的原因（可以是空的）。插件连的
 * 没有负载、端口转发，自动列出的没有端口转发。 */
export function OpenDetail(props: { host: string; since?: number; lost?: string; onEnd: () => void }) {
  void tick.value;
  const { host } = props;
  const head = S.headOf(host);
  const address = head?.address ?? "";
  const ssh = !!head && !head.way.id;
  const stops = S.detail(host)?.stops ?? [];
  const jumps = stops.slice(1, -1);
  const lasted = props.since ? uptime_text(Date.now() / 1000 - props.since) : null;
  return (
    <aside class="tdet">
      <h2>{head?.name ?? host}</h2>
      {props.lost !== undefined && <p class="ly-nt">{[t("连接已断开"), props.lost].filter(Boolean).join(" · ")}</p>}
      <div class="ly-acts">
        <button class="btn" onClick={props.onEnd}>
          {props.lost === undefined ? t("断开连接") : t("关闭连接")}
        </button>
      </div>
      <Facts
        rows={[
          [
            t("主机地址"),
            <span class="tdad">
              <code>{address}</code>
              <button class="ib" title={t("复制")} onClick={() => void copyText(address)}>
                <Icon name="copy" />
              </button>
            </span>,
          ],
          !!stops[0] && [t("发起连接"), stops[0]],
          jumps.length > 0 && [t("跳板机"), jumps.join(t("、"))],
          !!lasted && [t("已连接"), lasted],
        ]}
      />
      {ssh && <HostLoad key={host} host={host} />}
      {ssh && head.own && <HostForwards host={host} />}
    </aside>
  );
}
