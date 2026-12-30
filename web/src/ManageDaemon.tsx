// 管理此主机 → 常驻进程（同电脑版 fr-tasks/src/tasks/daemon.rs、logon.rs、fr-ui/src/proxy.rs）。Windows 密码要在
// 主机上提权保存（网页的连接不能改），这里只看状态。
import type { ComponentChildren } from "preact";
import { useEffect, useState } from "preact/hooks";
import { proxy_typed } from "./core/fr_web";
import { t, tf } from "./i18n";
import { call, core, generation, handshake, hostName, link, tick } from "./state";
import { Btn, Card, Drop, Lead, Line, PrefPage } from "./prefs";
import { attempt, Check, fail, reason, Switch } from "./ui";
import { Disconnected } from "./conn";
import { Icon } from "./icons";

interface Said {
  text: string;
  tone: "ok" | "warn" | "mut";
}
interface View {
  facts: string;
  guarded: boolean;
  autostart_title: string;
  autostart_text: string;
  autostart_on: boolean;
  autostart_usable: boolean;
  autostart_error: string;
  autostart_warn?: string;
  logon?: Said;
  logon_warn?: string;
  tray?: boolean;
  awake?: boolean;
  awake_state?: Said;
  sleep?: boolean;
  sleep_after: number;
  sleep_text: string;
  sleep_choices: [number, string][];
  proxy?: { saved: string; opencode_standalone: boolean; state?: Said; waiting: number };
}

function apply(ops: unknown): Promise<boolean> {
  return attempt(() => call("state.apply", { ops }));
}

/** 要留意的一句：前面一个三角（同电脑版 warning_note）。 */
export function WarnNote(props: { text: string }) {
  return (
    <span class="pf-warn">
      <Icon name="triangleAlert" />
      <span>{props.text}</span>
    </span>
  );
}

/** 一句状态，不好的有颜色。 */
function State(props: { line: Said }) {
  const { tone, text } = props.line;
  return <span class={tone === "warn" ? tone : undefined}>{text}</span>;
}

export function DaemonSection() {
  void tick.value;
  const host = core();
  const live = link.value.phase === "live";
  // 重启：叫常驻进程用自己这一版重起一遍（同电脑版、`kuai daemon restart`），会话照留。页面跟着断开，自己重连。
  // 网页就跑在它上面，关闭了就没法从这里再启动：不给「关闭…」
  const [restarting, setRestarting] = useState(false);
  // 重连上了（新的那个常驻进程）：不再写「正在重启…」
  useEffect(() => setRestarting(false), [generation.value]);
  const restart = async () => {
    setRestarting(true);
    // 办成了不回答、连接直接断（Disconnected）；回答了就是没办成
    try {
      await call("daemon.move", {});
      setRestarting(false);
    } catch (err) {
      if (err instanceof Disconnected) return;
      setRestarting(false);
      fail(reason(err));
    }
  };
  const [status, setStatus] = useState<unknown>(null);
  const [round, setRound] = useState(0);
  const [proxy, setProxy] = useState<string | null>(null);
  const hello = handshake();
  const windows = hello?.os === "windows";
  const view = host ? (JSON.parse(host.daemon_view(status ? JSON.stringify(status) : "", hostName(), windows, JSON.stringify(hello?.capabilities ?? []))) as View) : null;
  // 状态：一进来问一次；代理连不上时 3 秒、别的 10 秒再问（代理就绪、阻止睡眠的状态会变）
  const waitingProxy = Boolean(view?.proxy?.saved) && view?.proxy?.state?.tone !== "ok";
  useEffect(() => {
    if (!live) return;
    let alive = true;
    void call("daemon.status", {}).then(
      (got) => alive && setStatus(got),
      () => undefined,
    );
    const timer = window.setTimeout(() => alive && setRound((n) => n + 1), waitingProxy ? 3000 : 10000);
    return () => {
      alive = false;
      window.clearTimeout(timer);
    };
  }, [live, generation.value, round]);
  // 没连着（不是在重启）：同电脑版只写一行，不留上次问到的运行时长、终端数
  if (!host || !view || (!live && !restarting))
    return (
      <PrefPage title={t("常驻进程|标题")} back="/manage">
        <Lead>{t("主机未连接")}</Lead>
      </PrefPage>
    );
  const page = (body: ComponentChildren) => (
    <PrefPage title={t("常驻进程|标题")} note={t("kuaid · 管理终端和定时任务")} back="/manage">
      {body}
    </PrefPage>
  );
  const recheck = (after: number) => window.setTimeout(() => setRound((n) => n + 1), after);
  const saved = view.proxy?.saved ?? "";
  const typed = proxy ?? saved;
  let proxyBad: string | null = null;
  let proxyValue = "";
  try {
    proxyValue = proxy_typed(typed);
  } catch (err) {
    proxyBad = reason(err);
  }
  // 按存的写法比：填了等价的写法（少了 http://、多了末尾的 /）不算改了，照样看得到现在的情况
  const proxyChanged = !proxyBad && proxyValue !== saved;
  const saveProxy = async () => {
    if (!proxyChanged) return;
    if (await apply([{ op: "set_proxy", proxy: proxyValue }])) {
      setProxy(null);
      recheck(500);
    }
  };
  const busy = !live || restarting;
  const proxyState = proxyBad ? (
    <span class="bad">{proxyBad}</span>
  ) : (
    !proxyChanged &&
    view.proxy?.state && (
      <>
        <State line={view.proxy.state} />
        {view.proxy.waiting > 0 && ` · ${tf("{n} 个会话等待中", { n: view.proxy.waiting })}`}
      </>
    )
  );
  return page(
    <>
      <Card>
        {/* 第一行：「运行中」，下面写运行了多久这些 */}
        <Line
          title={
            restarting ? (
              <span class="mdae-now">
                <i class="spin sm" />
                {t("正在重启…")}
              </span>
            ) : (
              t("运行中")
            )
          }
          note={view.facts}
          more={
            view.guarded &&
            !restarting && <WarnNote text={t("常驻进程经 SSH 启动，终端中无法读取 Windows 凭据管理器，也无法访问目录联接和符号链接（例如 nvm 的 Node.js）。请在该主机上打开 Kuai。")} />
          }
        >
          <Btn disabled={busy} title={t("保留会话")} onClick={() => void restart()}>
            {t("重启")}
          </Btn>
        </Line>
        <Line
          title={view.autostart_title}
          note={view.autostart_text}
          more={
            (view.autostart_error || view.autostart_warn) && (
              <>
                {view.autostart_error && <span>{view.autostart_error}</span>}
                {view.autostart_warn && <WarnNote text={view.autostart_warn} />}
              </>
            )
          }
        >
          <Switch
            small
            on={view.autostart_on}
            label={view.autostart_title}
            disabled={busy || !view.autostart_usable}
            onChange={(on) =>
              void attempt(async () => {
                setStatus(await call("autostart.set", { enabled: on }));
              })
            }
          />
        </Line>
        {view.tray !== undefined && (
          <Line title={t("在通知区显示图标")} note={t("查看运行情况，重启或关闭常驻进程。")}>
            <Switch small on={view.tray} label={t("在通知区显示图标")} disabled={busy} onChange={(on) => void apply(JSON.parse(host.set_tray(on)))} />
          </Line>
        )}
        {view.logon && (
          <Line
            title={t("Windows 密码")}
            note={`${t("无人登录时，常驻进程用此密码读取凭据管理器（例如 Antigravity CLI 的登录）。由任务计划程序保存。")}\n${t("在该主机上的 Kuai 中设置。")}`}
            more={view.logon_warn && <WarnNote text={view.logon_warn} />}
          >
            <State line={view.logon} />
          </Line>
        )}
        {view.awake !== undefined && (
          <Line title={t("AI 工作时阻止系统睡眠")} note={t("屏幕照常关闭。")} more={view.awake_state && <State line={view.awake_state} />}>
            <Switch
              small
              on={view.awake}
              label={t("AI 工作时阻止系统睡眠")}
              disabled={busy}
              onChange={(on) => void apply(JSON.parse(host.set_awake(on))).then((ok) => ok && recheck(1000))}
            />
          </Line>
        )}
        {view.sleep !== undefined && (
          <Line title={t("休眠闲置的 AI 会话")} note={t("结束程序以释放内存，可随时恢复。")}>
            <Drop
              text={view.sleep_text}
              disabled={busy || !view.sleep}
              items={() => view.sleep_choices.map(([minutes, text]) => ({ text, on: minutes === view.sleep_after, run: () => void apply(JSON.parse(host.set_sleep(true, minutes))) }))}
            />
            <Switch small on={view.sleep} label={t("休眠闲置的 AI 会话")} disabled={busy} onChange={(on) => void apply(JSON.parse(host.set_sleep(on, 0)))} />
          </Line>
        )}
        {view.proxy && (
          <Line below title={t("代理|标题")} note={t("终端、对话会话和 Git 经此代理访问网络，SSH 除外；对新建的会话生效。")}>
            <div class="mdae-proxy">
              <input
                class="field"
                placeholder={tf("例如 {example}", { example: "http://127.0.0.1:7890" })}
                value={typed}
                disabled={busy}
                spellcheck={false}
                autocomplete="off"
                onInput={(event) => setProxy(event.currentTarget.value)}
                onKeyDown={(event) => event.key === "Enter" && !event.isComposing && void saveProxy()}
              />
              <Btn tone={proxyChanged ? "pri" : undefined} disabled={busy || !proxyChanged} onClick={() => void saveProxy()}>
                {t("保存")}
              </Btn>
              {proxyState && <span class="mdae-ps">{proxyState}</span>}
              {saved && (
                <Check
                  label={t("OpenCode 也经此代理（以 --standalone 启动）")}
                  on={view.proxy.opencode_standalone}
                  onChange={(on) => void (!busy && apply(JSON.parse(host.set_opencode_standalone(on))))}
                />
              )}
            </div>
          </Line>
        )}
      </Card>
      <p class="pf-lead after">{t("退出 Kuai 后，终端和定时任务继续运行。更新 Kuai 时终端不中断。")}</p>
    </>,
  );
}
