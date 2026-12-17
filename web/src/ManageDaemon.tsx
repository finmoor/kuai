// 管理此主机 → 常驻进程（同电脑版 fr-tasks/src/tasks/daemon.rs、fr-ui/src/proxy.rs）。网页就跑在这个常驻进程
// 上，没有「重启」；Windows 密码要在主机上提权保存，这里只看状态。
import { useEffect, useState } from "preact/hooks";
import { proxy_typed } from "./core/fr_web";
import { Back } from "./Head";
import { t, tf } from "./i18n";
import { call, core, generation, handshake, hostName, link, narrow, tick } from "./state";
import { attempt, confirm, fail, Item, Popup, reason, Switch } from "./ui";
import { Disconnected } from "./conn";
import { Icon } from "./icons";

interface Line {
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
  logon?: Line;
  logon_warn?: string;
  awake?: boolean;
  awake_state?: Line;
  sleep?: boolean;
  sleep_after: number;
  sleep_text: string;
  sleep_choices: [number, string][];
  proxy?: { saved: string; opencode_standalone: boolean; state?: Line; waiting: number };
}

function apply(ops: unknown): Promise<boolean> {
  return attempt(() => call("state.apply", { ops }));
}

export function DaemonSection() {
  void tick.value;
  const host = core();
  const live = link.value.phase === "live";
  // 重启：叫常驻进程用自己这一版重起一遍（同 `kuai daemon restart`），会话照留。页面跟着断开，自己重连。
  // 电脑版是结束它、由转接程序再拉起；网页没有转接程序，结束了就没人拉起
  const [restarting, setRestarting] = useState(false);
  // 重连上了（新的那个常驻进程）：不再写「正在重启…」
  useEffect(() => setRestarting(false), [generation.value]);
  const restart = async () => {
    const ok = await confirm({
      title: tf("重启 {host} 上的常驻进程？", { host: hostName() }),
      body: t("终端和对话会话保留，页面断开片刻后重连。"),
      action: t("重启"),
    });
    if (!ok) return;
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
  if (!host || !view) return <div class="empty">{t("主机未连接")}</div>;
  const recheck = (after: number) => window.setTimeout(() => setRound((n) => n + 1), after);
  const typed = proxy ?? view.proxy?.saved ?? "";
  let proxyBad: string | null = null;
  let proxyValue = "";
  try {
    proxyValue = proxy_typed(typed);
  } catch (err) {
    proxyBad = reason(err);
  }
  const saveProxy = async () => {
    if (proxyBad || proxyValue === (view.proxy?.saved ?? "")) return;
    if (await apply([{ op: "set_proxy", proxy: proxyValue }])) {
      setProxy(null);
      recheck(500);
    }
  };
  return (
    <div class="pg mpg mdae">
      <h2>
        {narrow.value && <Back to="/manage" />}
        {t("常驻进程")}
        <small>{t("kuaid · 管理终端和定时任务")}</small>
      </h2>
      <div class="dcard">
        {/* 第一行（同电脑版）：点、「运行中」、运行了多久这些写在一行里 */}
        <div class="drow dlive">
          <span class={`dot ${live ? "ok" : "off"}`} />
          <span class={`dst ${live && !restarting ? "ok" : ""}`}>{restarting ? t("正在重启…") : live ? t("运行中") : t("主机未连接")}</span>
          {view.facts && <span class="dfacts">{view.facts}</span>}
          <button class="btn sm" disabled={!live || restarting} onClick={() => void restart()}>
            <Icon name="refresh" />
            {t("重启…")}
          </button>
        </div>
        {view.guarded && <p class="dwarn">{t("常驻进程经 SSH 启动，终端中无法访问目录联接和符号链接（例如 nvm 的 Node.js）。请在该主机上打开 Kuai。")}</p>}
        <div class="drow">
          <span class="dmain">
            <b>{view.autostart_title}</b>
            <small>{view.autostart_text}</small>
            {view.autostart_error && <small class="bad">{view.autostart_error}</small>}
          </span>
          <Switch
            on={view.autostart_on}
            label={view.autostart_title}
            disabled={!live || !view.autostart_usable}
            onChange={(on) =>
              void attempt(async () => {
                setStatus(await call("autostart.set", { enabled: on }));
              })
            }
          />
        </div>
        {view.autostart_warn && <p class="dwarn">{view.autostart_warn}</p>}
        {view.logon && (
          <div class="drow">
            <span class="dmain">
              <b>{t("Windows 密码")}</b>
              <small>{t("无人登录时，常驻进程用此密码读取凭据管理器（例如 Antigravity CLI 的登录）。由任务计划程序保存。")}</small>
              <small>{t("在该主机上的 Kuai 中设置。")}</small>
            </span>
            <span class={`dstate ${view.logon.tone}`}>{view.logon.text}</span>
          </div>
        )}
        {view.logon_warn && <p class="dwarn">{view.logon_warn}</p>}
        {view.awake !== undefined && (
          <div class="drow">
            <span class="dmain">
              <b>{t("AI 工作时阻止系统睡眠")}</b>
              <small>{t("屏幕照常关闭。")}</small>
              {view.awake_state && (
                <small class={`dstate ${view.awake_state.tone}`}>
                  <i class="dot" />
                  {view.awake_state.text}
                </small>
              )}
            </span>
            <Switch
              on={view.awake}
              label={t("AI 工作时阻止系统睡眠")}
              disabled={!live}
              onChange={(on) => void apply(JSON.parse(host.set_awake(on))).then((ok) => ok && recheck(1000))}
            />
          </div>
        )}
        {view.sleep !== undefined && (
          <div class="drow">
            <span class="dmain">
              <b>{t("休眠闲置的 AI 会话")}</b>
              <small>{t("结束程序以释放内存，可随时恢复。")}</small>
            </span>
            <Popup
              button={(open, toggle) => (
                <button class={`btn sm sel ${open ? "on" : ""}`} disabled={!live || !view.sleep} onClick={toggle}>
                  <span class="tx">{view.sleep_text}</span>
                  <Icon name="down" />
                </button>
              )}
            >
              {(close) => (
                <>
                  {view.sleep_choices.map(([minutes, text]) => (
                    <Item
                      key={minutes}
                      icon={minutes === view.sleep_after ? "check" : "clock"}
                      text={text}
                      on={minutes === view.sleep_after}
                      onClick={() => {
                        close();
                        void apply(JSON.parse(host.set_sleep(true, minutes)));
                      }}
                    />
                  ))}
                </>
              )}
            </Popup>
            <Switch on={view.sleep} label={t("休眠闲置的 AI 会话")} disabled={!live} onChange={(on) => void apply(JSON.parse(host.set_sleep(on, 0)))} />
          </div>
        )}
        {view.proxy && (
          <div class="drow col">
            <span class="dmain">
              <b>{t("代理|标题")}</b>
              <small>{t("终端、对话会话和 Git 经此代理访问网络，SSH 除外；对新建的会话生效。")}</small>
            </span>
            <div class="dproxy">
              <input
                class="field mono"
                placeholder={tf("例如 {example}", { example: "http://127.0.0.1:7890" })}
                value={typed}
                disabled={!live}
                onInput={(event) => setProxy(event.currentTarget.value)}
                onKeyDown={(event) => event.key === "Enter" && void saveProxy()}
              />
              <button class="btn" disabled={!live || Boolean(proxyBad) || proxyValue === view.proxy.saved} onClick={() => void saveProxy()}>
                {t("保存")}
              </button>
              {proxyBad ? (
                <small class="dstate warn">{proxyBad}</small>
              ) : (
                proxy === null &&
                view.proxy.state && (
                  <small class={`dstate ${view.proxy.state.tone}`}>
                    {view.proxy.state.tone !== "mut" && <i class="dot" />}
                    {view.proxy.state.text}
                    {view.proxy.waiting > 0 && <span class="mut"> · {tf("{n} 个会话等待中", { n: view.proxy.waiting })}</span>}
                  </small>
                )
              )}
            </div>
            {view.proxy.saved && (
              <label class="chk">
                <input
                  type="checkbox"
                  checked={view.proxy.opencode_standalone}
                  disabled={!live}
                  onChange={(event) => void apply(JSON.parse(host.set_opencode_standalone(event.currentTarget.checked)))}
                />
                {t("OpenCode 也经此代理（以 --standalone 启动）")}
              </label>
            )}
          </div>
        )}
        <div class="drow dnote">{t("退出 Kuai 后，终端和定时任务继续运行。更新 Kuai 时终端不中断。")}</div>
      </div>
    </div>
  );
}
