// 远程页右边：打开着的文件、网页（插件的连接方式）。终端见 SshPage.tsx 的 TermPane。
import type { ComponentChildren } from "preact";
import { useEffect, useState } from "preact/hooks";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { WebPane } from "./PluginPage";
import { Gone, Graph, LackCover, PaneHead, rowMenu } from "./RemoteParts";
import { OpenDetail } from "./SshDetail";
import { SshFiles } from "./SshFiles";
import * as S from "./sshState";
import { core, go, link, narrow, reconnect, tick } from "./state";

export function OpenPane(props: { host: string; n: number; view: "files" | "web" }) {
  void tick.value;
  const { host, n, view } = props;
  const [reload, setReload] = useState(0);
  // 正看着的网页的地址：「在浏览器中打开」
  const [path, setPath] = useState("");
  const live = link.value.phase === "live";
  const head = S.headOf(host);
  const open = S.viewOf(host, view);
  const way = head?.way;
  const able = !!way && !way.missing && !way.refuse && way.views.some((one) => one.id === view);
  // 头一次来、页面重新加载过、和主机断过：打开它。插件说断了的等他点「重新连接」
  const asleep = !open || !!open.idle;
  useEffect(() => {
    if (live && able && asleep) S.openView(host, view, false);
  }, [live, able, asleep]);
  if (!head || !way) return <Gone text={core()?.has_store() ? tf("未找到主机 {id}", { id: host }) : ""} />;

  const state: S.TermState = live ? (open?.state ?? "connecting") : "unknown";
  const row = S.rowOf(S.keyOf(host, n));
  const label = row?.label || way.name;
  const now: S.TermRow = { term: "", host, number: n, label, named: false, reason: "", ...row, view, state };
  const again = () => S.openView(host, view, false);
  const close = () => void S.closeView(host, n);
  // 文件不用一直连着：列出来以后由两栏自己列
  const listed = view === "files" && open?.state === "connected";
  const web = view === "web" ? open?.web : undefined;
  // 插件说断开了、网页还在：写原因、重新连接归网页自己（plugins/docs/connect.md），不往上盖
  const alone = state === "lost" && (web?.port ?? 0) > 0;
  const shown = state === "connected" || alone;

  const stops = S.detail(host)?.stops ?? [];
  const graph = (bad: boolean, result: string): S.GraphRow[] => [
    {
      label: "",
      stops: stops.map((name) => ({ name, machine: false })),
      // 经跳板机的不知道断在哪一段
      links: stops.slice(1).map((_, at) => (bad ? (stops.length === 2 ? "bad" : "idle") : at === 0 ? "run" : "idle")),
      result,
      bad,
      dim: false,
    },
  ];
  let cover: ComponentChildren = null;
  if (way.missing || way.refuse) cover = <LackCover name={head.name} way={way} />;
  else if (!able) cover = <div class="empty in">{t("未找到此页面")}</div>;
  else if (state === "connecting") {
    cover = (
      <div class="scover">
        <div class="in">
          <h3>
            <i class="spin" />
            {tf("正在连接 {name}…", { name: head.address || head.name })}
          </h3>
          <Graph rows={graph(false, open?.note || t("正在连接…"))} />
          <button class="btn" onClick={close}>
            {t("取消")}
          </button>
        </div>
      </div>
    );
  } else if (state === "failed") {
    cover = (
      <div class="scover">
        <div class="in">
          <h3>
            <i class="sd bad" />
            {tf("无法连接 {host}", { host: head.name })}
          </h3>
          <Graph rows={graph(true, t("连接失败"))} />
          {open?.reason && <p class="why">{open.reason}</p>}
          <div class="bs">
            <button class="btn pri" onClick={again}>
              {t("重试")}
            </button>
            {head.own && (
              <button class="btn" onClick={() => go(`/ssh/edit/${encodeURIComponent(host)}`)}>
                {t("编辑…")}
              </button>
            )}
          </div>
        </div>
      </div>
    );
  } else if (state === "unknown") {
    cover = (
      <div class="slost">
        <i class="sd off" />
        <b>{tf("{host} 未连接", { host: S.origin() })}</b>
        <span class="why" />
        <button class="btn pri" onClick={() => reconnect()}>
          {t("重新连接")}
        </button>
      </div>
    );
  } else if (state === "lost" && !open?.idle && !alone) {
    cover = (
      <div class="slost">
        <i class="sd off" />
        <b>{t("连接已断开")}</b>
        <span class="why raw" title={open?.reason}>
          {open?.reason}
        </span>
        <button class="btn pri" onClick={again}>
          {t("重新连接")}
        </button>
        <button class="btn" onClick={close}>
          {t("关闭")}
        </button>
      </div>
    );
  }

  const tools = view === "web" && (
    <>
      <button class="ib" title={t("重新加载")} disabled={!shown} onClick={() => setReload(reload + 1)}>
        <Icon name="rotate" />
      </button>
      <button class="ib" title={t("在浏览器中打开")} disabled={!shown || !path} onClick={() => window.open(path, "_blank", "noopener")}>
        <Icon name="ext" />
      </button>
    </>
  );
  const side = view === "web" && shown && (narrow.value ? S.detailDrawer.value : S.showDetail.value);
  return (
    <div class="spane">
      <PaneHead
        host={host}
        n={n}
        view={view}
        name={head.name}
        label={label}
        address={head.address}
        color={head.color}
        way={way}
        flip
        tools={tools}
        detail={view === "web"}
        more={() => rowMenu(now, head.name)}
      />
      {listed && able ? (
        <SshFiles host={host} term="" />
      ) : (
        <div class="termrow">
          <div class="termcol">
            <div class="termwrap rweb">
              {web && able && <WebPane view={web.view} web={web} reload={reload} onPath={setPath} />}
              {cover}
            </div>
          </div>
          {side && <OpenDetail host={host} since={open?.since} lost={alone ? open?.reason : undefined} onEnd={close} />}
        </div>
      )}
    </div>
  );
}
