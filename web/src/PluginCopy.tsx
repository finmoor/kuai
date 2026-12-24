// 「复制到…」（同电脑版 fr-app/src/plugins_copy.rs）：把一个另装的插件复制到其他主机。复制过去是未确认的，每台
// 那一行给「前往启用」。
import { useEffect, useRef, useState } from "preact/hooks";
import type { Conn } from "./conn";
import { plugin_copy_target } from "./core/fr_web";
import { t, tf } from "./i18n";
import { PCheck } from "./ManagePresets";
import { connection, hostName, otherHosts, quietOn } from "./state";
import { Dialog, fail, reason } from "./ui";

type State = "checking" | "cannot" | "can" | "copying" | "done" | "failed";
interface Target {
  chain: string;
  name: string;
  state: State;
  /** 不能选的原因、出的错 */
  note: string;
  on: boolean;
}

export function PluginCopyDialog(props: { name: string; onClose: () => void }) {
  const [targets, setTargets] = useState<Target[]>(() =>
    otherHosts().map((one) => ({ ...one, state: "checking", note: "", on: false })),
  );
  const [started, setStarted] = useState(false);
  /** 各台另开的连接：问一次、复制用同一条，关对话框时关掉；正在复制的等复制完 */
  const conns = useRef(new Map<string, Conn>());
  const copying = useRef(new Set<string>());
  const left = useRef(false);
  const put = (chain: string, change: Partial<Target>) =>
    setTargets((now) => now.map((one) => (one.chain === chain ? { ...one, ...change } : one)));
  useEffect(() => {
    let gone = false;
    const check = async (chain: string) => {
      let opened;
      try {
        opened = await quietOn(chain);
      } catch {
        return put(chain, { state: "cannot", note: t("未连接") });
      }
      const { conn, hello } = opened;
      if (gone) return conn.close();
      conns.current.set(chain, conn);
      if (!hello.capabilities.includes("plugins")) return put(chain, { state: "cannot", note: t("对方的常驻进程版本过旧") });
      try {
        const list = await conn.call("plugin.list", {});
        const { can, note } = JSON.parse(plugin_copy_target(JSON.stringify(list), props.name)) as { can: boolean; note: string };
        put(chain, { state: can ? "can" : "cannot", note });
      } catch (err) {
        put(chain, { state: "cannot", note: reason(err) });
      }
    };
    for (const one of targets) void check(one.chain);
    return () => {
      gone = left.current = true;
      for (const [chain, conn] of conns.current) if (!copying.current.has(chain)) conn.close();
    };
  }, []);
  const picks = targets.filter((one) => one.on && one.state === "can");
  const copy = async () => {
    const from = connection();
    if (!from || picks.length === 0) return;
    setStarted(true);
    for (const one of picks) {
      copying.current.add(one.chain);
      put(one.chain, { state: "copying" });
    }
    /** 一台复制完了；对话框已经关了的：没成的提示，连接关掉 */
    const over = (one: Target, change: Partial<Target>) => {
      copying.current.delete(one.chain);
      put(one.chain, change);
      if (!left.current) return;
      conns.current.get(one.chain)?.close();
      if (change.state === "failed") fail(tf("复制插件「{name}」到「{host}」失败：{err}", { name: props.name, host: one.name, err: change.note ?? "" }));
    };
    try {
      const { result, payload } = await from.fetch<object>("plugin.export", { name: props.name });
      for (const one of picks)
        (conns.current.get(one.chain)?.call("plugin.import", { ...result, from: hostName() }, payload) ?? Promise.reject(new Error(t("未连接")))).then(
          () => over(one, { state: "done" }),
          (err) => over(one, { state: "failed", note: reason(err) }),
        );
    } catch (err) {
      for (const one of picks) over(one, { state: "failed", note: reason(err) });
    }
  };
  return (
    <Dialog title={tf("复制插件「{name}」到其他主机", { name: props.name })} onClose={props.onClose} width={480}>
      <div class="pgc">
        {targets.map((one) => (
          <div key={one.chain} class="pgc-r">
            <PCheck label={one.name} on={one.on} disabled={started || one.state !== "can"} onChange={(on) => put(one.chain, { on })} />
            <span class={`pgc-n ${one.state}`} title={one.note || undefined}>
              {one.state === "checking" && t("正在检查…")}
              {one.state === "copying" && t("正在复制…")}
              {one.state === "done" && (
                <>
                  <span>{t("已复制，尚未启用")}</span>
                  <a
                    class="lk"
                    href={`${one.chain ? `/h/${encodeURIComponent(one.chain)}` : ""}/manage/plugins`}
                    onClick={() => one.chain && sessionStorage.setItem(`kuai.host:${one.chain}`, one.name)}
                  >
                    {t("前往启用")}
                  </a>
                </>
              )}
              {(one.state === "cannot" || one.state === "failed") && one.note}
            </span>
          </div>
        ))}
        <small class="mut">{t("复制后为「未确认」，在该主机上启用前不会运行。")}</small>
      </div>
      <div class="dbtns">
        {started ? (
          <button class="btn pri" onClick={props.onClose}>
            {targets.some((one) => one.state === "copying") ? t("后台继续") : t("完成")}
          </button>
        ) : (
          <>
            <button class="btn" onClick={props.onClose}>
              {t("取消")}
            </button>
            <button class="btn pri" disabled={picks.length === 0} onClick={() => void copy()}>
              {t("复制")}
            </button>
          </>
        )}
      </div>
    </Dialog>
  );
}
