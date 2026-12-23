// 「管理此主机 → 连接」和「添加主机」里两张表单（SSH 的在 ManageConn.tsx，插件接入方式的在 ConnReach.tsx）共用的：
// 一格的画法、诊断和测试连接的对话框。
import type { ComponentChildren } from "preact";
import { useEffect, useState } from "preact/hooks";
import type { Conn } from "./conn";
import { conn_checks, conn_report, server_target } from "./core/fr_web";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { failure, link, openOn, reconnect, via, type Hello } from "./state";
import { Check, Dialog, reason } from "./ui";

interface CheckRow {
  name: string;
  state: "wait" | "ok" | "bad" | "skip" | "note";
  text: string;
  note: string;
  raw: string;
}
export type ServerJson = Record<string, unknown> & { id: string; name: string; destination: string };

/** 存成什么（核心的 `conn::Saved`）。 */
export interface Saved {
  ops: { op: string; server?: ServerJson }[];
  id: string;
  secret: "keep" | "save" | "forget" | "drop";
  unbound?: "password" | "passphrase" | null;
  reconnect: boolean;
}

/** 名单所在的那台：连接、它的握手、名字（null 是登录的这台，同电脑版的「本机」）。 */
export interface Owner {
  conn: Conn;
  hello: Hello;
  name: string | null;
}

export const copy = (text: string) => void navigator.clipboard?.writeText(text);

/** 一格：上面是名字（右边可以带个小按钮、一句话），下面是填的地方（同电脑版 host_form `field`）。 */
export function Field(props: { label: string; aside?: ComponentChildren; class?: string; children: ComponentChildren }) {
  return (
    <div class={`cfield ${props.class ?? ""}`}>
      <div class="cflab">
        <span>{props.label}</span>
        {props.aside}
      </div>
      {props.children}
    </div>
  );
}

// ---------- 诊断、测试连接（同电脑版 fr-ui/src/diagnose.rs） ----------

interface Listed {
  id: string;
  name: string;
  destination: string;
  jump?: string;
}

/** 名单里的各台，插件自动列出的在后。 */
export function allOf(store: unknown): ServerJson[] {
  const { servers = [], found = [] } = store as { servers?: ServerJson[]; found?: { servers?: ServerJson[] }[] };
  return [...servers, ...found.flatMap((one) => one.servers ?? [])];
}

export function serverOf(store: unknown, id: string): ServerJson | null {
  return allOf(store).find((one) => one.id === id) ?? null;
}

function listed(store: unknown): Listed[] {
  return (store as { servers?: Listed[] }).servers ?? [];
}

/** 经 `jump` 连要依次经过的几台的名字（从直接连的那台起）。 */
function jumpNames(store: unknown, jump: string | undefined): string[] {
  const all = listed(store);
  const names: string[] = [];
  for (let at = jump; at && names.length < all.length; ) {
    const server = all.find((one) => one.id === at);
    if (!server) break;
    names.unshift(server.name);
    at = server.jump;
  }
  return names;
}

/** 复制出去的开头：版本、系统、诊断时间（`2026-12-18 10:00:00 +08:00`）。 */
function reportHead(at: Date): string {
  const two = (n: number) => String(n).padStart(2, "0");
  const off = -at.getTimezoneOffset();
  const zone = `${off < 0 ? "-" : "+"}${two(Math.floor(Math.abs(off) / 60))}:${two(Math.abs(off) % 60)}`;
  const time = `${at.getFullYear()}-${two(at.getMonth() + 1)}-${two(at.getDate())} ${two(at.getHours())}:${two(at.getMinutes())}:${two(at.getSeconds())} ${zone}`;
  return `Kuai ${__VERSION__}（${navigator.platform}）\n${tf("诊断时间 {time}", { time })}\n`;
}

const STEP_ICON: Record<CheckRow["state"], string> = { wait: "loader", ok: "circleCheck", bad: "circleX", skip: "circleMinus", note: "info" };

/**
 * 诊断已保存的主机（`saved`：照平常那条路真的连一次，连上了主机也就连上了），或表单里的「测试连接」
 * （`host.test`：只登录一次，不保存、不安装 kuaid）。
 */
export function DiagnoseDialog(props: {
  owner: Owner;
  store: unknown;
  server: ServerJson;
  saved: boolean;
  secret?: string;
  noSaved?: boolean;
  onClose: () => void;
}) {
  const [tested, setTested] = useState<object>({ running: { stage: null } });
  const [round, setRound] = useState(0);
  const [at, setAt] = useState(() => new Date());
  const [hide, setHide] = useState(true);
  const [preview, setPreview] = useState(false);
  useEffect(() => {
    setTested({ running: { stage: null } });
    setAt(new Date());
    const failed = (err: unknown) => {
      const details = (err as { details?: unknown }).details;
      const failure = details && typeof details === "object" ? details : null;
      // 没有登录阶段的细节：登录上以后才出的错（同电脑版 Fault::After），只对真的连有意义
      setTested({ failed: { message: reason(err), failure, after: props.saved && !failure } });
    };
    if (props.saved) {
      let alive = true;
      let opened: Conn | null = null;
      openOn(via).then(
        (got) => {
          opened = got.conn;
          if (!alive) return;
          const hello = got.hello as Hello & { daemon?: boolean };
          setTested({ connected: { version: hello.version, git: hello.git, windows: hello.os === "windows", daemon: Boolean(hello.daemon) } });
          got.conn.close();
          // 连上了：这一页的连接也接回来
          if (link.value.phase !== "live") reconnect();
        },
        (err) => alive && failed(err),
      );
      return () => {
        alive = false;
        opened?.close();
      };
    }
    const stream = props.owner.conn.stream(
      "host.test",
      {
        server: props.server,
        ...(props.secret ? { secret: props.secret } : {}),
        ...(props.noSaved ? { no_saved: true } : {}),
      },
      (head) => {
        const stage = (head.result as { stage?: number } | undefined)?.stage;
        if (typeof stage === "number") setTested({ running: { stage } });
      },
    );
    stream.done.then(({ head }) => setTested({ done: head.result }), failed);
    return () => stream.cancel();
  }, [round]);
  const store = JSON.stringify(props.store);
  const server = JSON.stringify(props.server);
  const state = JSON.stringify(tested);
  const { hello } = props.owner;
  const checks = JSON.parse(conn_checks(store, server, state, hello.version, hello.machine)) as CheckRow[];
  const jumps = jumpNames(props.store, props.server.jump as string | undefined);
  let intro = server_target(server, hello.machine);
  if (jumps.length > 0) intro = tf("{intro} · 经跳板机 {names}", { intro, names: jumps.join(" → ") });
  if (!props.saved) intro = tf("{intro}。按表单设置测试，不保存设置，不安装或启动 kuaid。", { intro });
  const running = "running" in tested;
  const report = () => {
    const errors = props.saved && failure.value ? [`${props.server.name}  ${failure.value}`] : [];
    return conn_report(store, server, state, hello.version, hello.machine, reportHead(at), JSON.stringify(errors), hide, hello.home);
  };
  return (
    <Dialog
      title={props.saved ? tf("诊断 {name}", { name: props.server.name }) : tf("测试连接 {name}", { name: props.server.name })}
      onClose={props.onClose}
      width={680}
      class="mdlg cdiag"
    >
      <p class="cdg-intro">{intro}</p>
      {preview ? (
        <div class="cdg-report">
          {report()
            .split("\n")
            .map((line, index) => (
              <div key={index}>{line || " "}</div>
            ))}
        </div>
      ) : (
        <div class="cdg-steps">
          {checks.map((check) => (
            <div key={check.name} class={`cdg-row ${check.state}`}>
              <span class="cdg-ic">
                <Icon name={STEP_ICON[check.state]} />
              </span>
              <span class="cdg-name">{check.name}</span>
              <span class="cdg-text">
                <span class="cdg-t">{check.text}</span>
                {check.note && <small>{check.note}</small>}
                {check.raw && <code>{check.raw}</code>}
              </span>
            </div>
          ))}
        </div>
      )}
      <div class="cdg-hide">
        <Check label={t("复制时隐藏主机地址和用户名")} on={hide} onChange={setHide} />
        <small>{t("密码、口令和令牌不会复制。")}</small>
      </div>
      <div>
        <button class="btn xs cgh" onClick={() => setPreview(!preview)}>
          <Icon name={preview ? "down" : "right"} />
          {preview ? t("返回检查结果") : t("预览复制内容")}
        </button>
      </div>
      <div class="cdg-btns">
        <button class="btn sm" disabled={running} onClick={() => setRound((n) => n + 1)}>
          <Icon name="refresh" />
          {t("重新诊断")}
        </button>
        <span class="sp" />
        <button class="btn sm" onClick={props.onClose}>
          {t("关闭")}
        </button>
        <button
          class="btn sm pri"
          disabled={running}
          onClick={() => {
            copy(report());
            props.onClose();
          }}
        >
          <Icon name="copy" />
          {t("复制诊断信息")}
        </button>
      </div>
    </Dialog>
  );
}
