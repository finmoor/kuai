// 管理此主机 → 网页（同电脑版 fr-app/src/web_page.rs）：网页访问的设置、已登录的浏览器、登录码。网页本身就
// 跑在这上面：关闭前先问，改了端口且是从旧端口直接打开的就跳到新端口（Cookie 不分端口）。
import { useEffect, useRef, useState } from "preact/hooks";
import { qr, web_port_typed, web_view } from "./core/fr_web";
import { Back } from "./Head";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { account, call, generation, handshake, link, narrow, via } from "./state";
import { confirm, Dialog, fail, reason } from "./ui";

interface BrowserRow {
  id: string;
  name: string;
  line: string;
  online: boolean;
}
interface View {
  enabled: boolean;
  enabled_text: string;
  address: string;
  address_note: string;
  address_bad: boolean;
  port: number;
  port_note: string;
  port_bad: boolean;
  origin: string;
  missing: boolean;
  browsers: BrowserRow[];
}
interface Status {
  listening?: number | null;
}
interface Code {
  code: string;
  expires: number;
  url: string;
}

const copy = (text: string) => void navigator.clipboard?.writeText(text);

/** 只有本机打得开的地址（localhost、127.x）：不画二维码。 */
function loopback(url: string): boolean {
  try {
    const host = new URL(url).hostname;
    return host === "localhost" || host.startsWith("127.") || host === "[::1]";
  } catch {
    return true;
  }
}

function CodeDialog(props: { code: Code; onClose: () => void }) {
  const { code } = props;
  const image = loopback(code.url) ? null : (JSON.parse(qr(code.url)) as { size: number; path: string } | null);
  return (
    <Dialog title={t("登录码")} onClose={props.onClose}>
      <div class="wcode">
        {image && (
          <svg class="wqr" viewBox={`-2 -2 ${image.size + 4} ${image.size + 4}`} shape-rendering="crispEdges">
            <rect x="-2" y="-2" width={image.size + 4} height={image.size + 4} fill="#fff" />
            <path d={image.path} fill="#000" />
          </svg>
        )}
        <label class="dfield">
          <span>{t("链接")}</span>
          <span class="wcopy">
            <input class="field mono" readOnly value={code.url} onFocus={(event) => event.currentTarget.select()} />
            <button class="ib" title={t("复制")} onClick={() => copy(code.url)}>
              <Icon name="copy" />
            </button>
          </span>
        </label>
        <label class="dfield">
          <span>{t("登录码")}</span>
          <span class="wcopy">
            <input class="field mono big" readOnly value={code.code} onFocus={(event) => event.currentTarget.select()} />
            <button class="ib" title={t("复制")} onClick={() => copy(code.code)}>
              <Icon name="copy" />
            </button>
          </span>
        </label>
        <p class="mut">{t("10 分钟内有效，仅可使用一次。")}</p>
      </div>
      <div class="dbtns">
        <button class="btn" onClick={props.onClose}>
          {t("关闭")}
        </button>
      </div>
    </Dialog>
  );
}

export function WebSection() {
  const live = link.value.phase === "live";
  const can = live && (handshake()?.capabilities.includes("web") ?? false);
  const [status, setStatus] = useState<{ raw?: Status; view?: View; error?: string } | null>(null);
  const [port, setPort] = useState<string | null>(null);
  const [origin, setOrigin] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  // 提交中（失焦和回车可能接连触发：状态还没重画就挡住第二次）
  const flying = useRef(false);
  const [code, setCode] = useState<Code | null>(null);
  const take = (got: unknown) => {
    setStatus({ raw: got as Status, view: JSON.parse(web_view(JSON.stringify(got), -new Date().getTimezoneOffset())) as View });
    setPort(null);
    setOrigin(null);
  };
  const load = () => void call("web.get", {}).then(take, (err) => setStatus({ error: reason(err) }));
  useEffect(() => {
    if (can) load();
  }, [can, generation.value]);
  const head = (
    <h2>
      {narrow.value && <Back to="/manage" />}
      {t("网页")}
    </h2>
  );
  if (!can) return <div class="pg mpg">{head}<div class="empty">{t("主机未连接")}</div></div>;
  if (!status) return <div class="pg mpg">{head}<div class="empty">{t("正在读取…")}</div></div>;
  if (!status.view) return <div class="pg mpg">{head}<div class="empty bad">{status.error}</div></div>;
  const view = status.view;
  const mine = !via && account.value.phase === "in" ? account.value.me.browser.id : "";
  const set = async (change: { enabled?: boolean; port?: number; origin?: string }) => {
    if (flying.current) return null;
    flying.current = true;
    setBusy(true);
    try {
      const got = await call<Status>("web.set", change);
      take(got);
      return got;
    } catch (err) {
      fail(tf("无法更改网页访问：{err}", { err: reason(err) }));
      setPort(null);
      setOrigin(null);
      return null;
    } finally {
      flying.current = false;
      setBusy(false);
    }
  };
  const toggle = async (on: boolean) => {
    if (!on) {
      const ok = await confirm({
        title: t("关闭网页访问？"),
        body: t("所有浏览器将断开，须在该主机上重新开启。"),
        action: t("关闭"),
        danger: true,
      });
      if (!ok) return;
    }
    await set({ enabled: on });
  };
  const commitPort = async () => {
    if (busy || port === null) return;
    const typed = web_port_typed(port, view.port);
    if (!typed) {
      setPort(null);
      return;
    }
    const before = status.raw?.listening;
    const got = await set({ port: typed });
    // 这一页是从原来的端口直接打开的：跳到新端口
    const host = location.hostname;
    const direct = !via && (host === "localhost" || host.startsWith("127.")) && before && location.port === String(before);
    if (got?.listening && direct) {
      const next = new URL(location.href);
      next.port = String(got.listening);
      location.replace(next.href);
    }
  };
  const commitOrigin = () => {
    if (busy || origin === null) return;
    if (origin.trim() === view.origin) {
      setOrigin(null);
      return;
    }
    void set({ origin: origin.trim() });
  };
  const newCode = () =>
    void call<Code>("web.code", {}).then(
      (got) => {
        // 没设外部地址：用这一页的地址（访问者打得开的就是它），不是主机的 localhost
        const url = view.origin || via ? got.url : `${location.origin}/#k=${got.code}`;
        setCode({ ...got, url });
      },
      (err) => fail(tf("无法生成登录码：{err}", { err: reason(err) })),
    );
  const revoke = async (row: BrowserRow) => {
    const ok = await confirm({
      title: tf("移除「{name}」？", { name: row.name }),
      body: t("此浏览器须重新登录。"),
      action: t("移除"),
      danger: true,
    });
    if (!ok) return;
    await call("web.revoke", { id: row.id }).catch((err) => fail(tf("无法移除：{err}", { err: reason(err) })));
    load();
  };
  return (
    <div class="pg mpg mweb">
      {head}
      <div class="dcard">
        <div class="drow">
          <span class="dmain">
            <b>{t("网页访问")}</b>
            <small>{view.enabled_text}</small>
          </span>
          <button
            class={`sw ${view.enabled ? "on" : ""}`}
            role="switch"
            aria-checked={view.enabled}
            aria-label={t("网页访问")}
            disabled={busy}
            onClick={() => void toggle(!view.enabled)}
          />
        </div>
        <div class="drow stack">
          <span class="dmain">
            <b>{t("地址")}</b>
            <small class={view.address_bad ? "warn" : ""}>{view.address_note}</small>
          </span>
          {view.address && (
            <span class="wcopy">
              <code>{view.address}</code>
              <button class="ib" title={t("复制")} onClick={() => copy(view.address)}>
                <Icon name="copy" />
              </button>
            </span>
          )}
        </div>
        <div class="drow">
          <span class="dmain">
            <b>{t("端口")}</b>
            <small class={view.port_bad ? "warn" : ""}>{view.port_note}</small>
          </span>
          <input
            class="field mono wport"
            inputMode="numeric"
            value={port ?? String(view.port)}
            disabled={busy}
            onInput={(event) => setPort(event.currentTarget.value)}
            onBlur={() => void commitPort()}
            onKeyDown={(event) => event.key === "Enter" && event.currentTarget.blur()}
          />
        </div>
        <div class="drow stack">
          <span class="dmain">
            <b>{t("外部地址")}</b>
            <small>{t("经反向代理访问时填写。")}</small>
          </span>
          <input
            class="field mono worigin"
            placeholder={t("例如 https://kuai.example.com")}
            value={origin ?? view.origin}
            disabled={busy}
            onInput={(event) => setOrigin(event.currentTarget.value)}
            onBlur={commitOrigin}
            onKeyDown={(event) => event.key === "Enter" && event.currentTarget.blur()}
          />
        </div>
      </div>
      {view.missing && <p class="mfoot warn">{t("此版本未包含网页。")}</p>}
      <h3 class="mh3">
        {t("已登录的浏览器")}
        <span class="sp" />
        <button class="btn sm" disabled={!view.enabled} onClick={newCode}>
          {t("生成登录码…")}
        </button>
      </h3>
      <div class="dcard">
        {view.browsers.length === 0 && <div class="drow mut">{t("暂无已登录的浏览器")}</div>}
        {view.browsers.map((row) => (
          <div key={row.id} class="drow">
            <span class="dmain">
              <b>
                {row.name}
                {row.id === mine && <span class="btag">{t("此浏览器")}</span>}
              </b>
              <small class={row.online ? "ok" : ""}>{row.line}</small>
            </span>
            <button class="ib" title={t("移除")} onClick={() => void revoke(row)}>
              <Icon name="trash" />
            </button>
          </div>
        ))}
      </div>
      {code && <CodeDialog code={code} onClose={() => setCode(null)} />}
    </div>
  );
}
