// 管理此主机 → 网页（同电脑版 fr-app/src/web_page.rs）：网页访问的设置、已登录的浏览器、登录码。网页本身可能就
// 跑在这上面：关掉会断开这一页，先问；改了端口且是从旧端口直接打开的就跳到新端口（Cookie 不分端口）。
import { useEffect, useRef, useState } from "preact/hooks";
import { qr, web_port_typed, web_view } from "./core/fr_web";
import { Back } from "./Head";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { call, generation, handshake, link, narrow, via } from "./state";
import { confirm, Dialog, fail, reason, Switch } from "./ui";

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
  browsers?: { expires: number }[];
}
interface Code {
  code: string;
  expires: number;
  url: string;
}

const copy = (text: string) => void navigator.clipboard?.writeText(text);

/** 各浏览器到期那一刻这里的时区（比 UTC 快几分钟）：夏令时前后不同，同电脑版按那一刻算日期。 */
function offsets(status: Status): [number, number][] {
  return (status.browsers ?? []).map((one) => [one.expires, -new Date(one.expires * 1000).getTimezoneOffset()]);
}

/** 二维码（同电脑版 phones.rs qr_view）：300 见方的白底，四格白边，每格取整到屏幕像素。 */
function QrCode(props: { image: { size: number; path: string } }) {
  const { size, path } = props.image;
  const total = size + 8;
  const ratio = window.devicePixelRatio || 1;
  const side = (Math.max(1, Math.floor((300 * ratio) / total)) / ratio) * total;
  return (
    <div class="mweb-qr">
      <svg style={{ width: `${side}px`, height: `${side}px` }} viewBox={`-4 -4 ${total} ${total}`} shape-rendering="crispEdges">
        <path d={path} fill="#000" />
      </svg>
    </div>
  );
}

/** 一行等宽的文字加复制按钮（同电脑版 copy_line）。 */
function CopyLine(props: { text: string }) {
  return (
    <div class="mweb-line">
      <code>{props.text}</code>
      <button class="ib sm" title={t("复制")} onClick={() => copy(props.text)}>
        <Icon name="copy" />
      </button>
    </div>
  );
}

/** 登录码：链接、登录码；设了外部地址（手机也能打开）时左边放二维码。 */
function CodeDialog(props: { code: Code; share: boolean; onClose: () => void }) {
  const { code } = props;
  const image = props.share ? (JSON.parse(qr(code.url)) as { size: number; path: string } | null) : null;
  return (
    <Dialog title={t("登录码")} width={image ? 760 : 520} class="mdlg" onClose={props.onClose}>
      <div class="mweb-code">
        <div class="mweb-codebody">
          {image && <QrCode image={image} />}
          <div class="mweb-fields">
            <span>{t("链接")}</span>
            <CopyLine text={code.url} />
            <i class="mweb-gap" />
            <span>{t("登录码")}</span>
            <CopyLine text={code.code} />
          </div>
        </div>
        <p>{t("10 分钟内有效，仅可使用一次。")}</p>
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
    const raw = got as Status;
    setStatus({ raw, view: JSON.parse(web_view(JSON.stringify(got), JSON.stringify(offsets(raw)))) as View });
    setPort(null);
    setOrigin(null);
  };
  const load = () => void call("web.get", {}).then(take, (err) => setStatus({ error: reason(err) }));
  // 回到这一页、重连上：再读一遍（浏览器可能在别处登录、移除过）
  useEffect(() => {
    if (can) load();
  }, [can, generation.value]);
  // 读到之前、没连着、读不到：同电脑版只写一行
  const plain = (text: string) => (
    <div class="pg mpg mweb">
      {narrow.value && (
        <h2>
          <Back to="/manage" />
          {t("网页")}
        </h2>
      )}
      <div class="mset-plain">{text}</div>
    </div>
  );
  if (!can) return plain(t("主机未连接"));
  if (!status) return plain(t("正在读取…"));
  if (!status.view) return plain(status.error ?? "");
  const view = status.view;
  const running = view.enabled && Boolean(status.raw?.listening);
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
    // 关掉的是这一页所在的网页访问：这一页跟着断开，再也连不回来，先问（经转接管别的主机的不问，同电脑版）
    if (!on && !via) {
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
    const typed = web_port_typed(port);
    // 写法不对、不能用：框恢复成现在的；和现在的一样：不动
    if (!typed) {
      setPort(null);
      return;
    }
    if (typed === view.port) return;
    const before = status.raw?.listening;
    const got = await set({ port: typed });
    // 这一页是从原来的端口直接打开的：跳到新端口
    const host = location.hostname;
    const loop = host === "localhost" || host.startsWith("127.") || host === "[::1]";
    if (got?.listening && !via && loop && before && location.port === String(before)) {
      const next = new URL(location.href);
      next.port = String(got.listening);
      location.replace(next.href);
    }
  };
  const commitOrigin = () => {
    if (busy || origin === null || origin.trim() === view.origin) return;
    void set({ origin: origin.trim() });
  };
  // 没设外部地址：用这一页的地址（访问者打得开的就是它），不是主机的 localhost
  const codeUrl = (got: Code) => (view.origin || via ? got.url : `${location.origin}/#k=${got.code}`);
  const newCode = () =>
    void call<Code>("web.code", {}).then(
      (got) => setCode({ ...got, url: codeUrl(got) }),
      (err) => fail(tf("无法生成登录码：{err}", { err: reason(err) })),
    );
  // 在浏览器中打开：这一页所在的网页直接开新标签页（已经登录了）；别的主机设了外部地址的带登录码打开；
  // 没设的只听那台的 127.0.0.1，这里打不开
  const reachable = !via || Boolean(view.origin);
  const openBrowser = () => {
    if (!via) {
      window.open(`${location.origin}/`, "_blank", "noopener");
      return;
    }
    const tab = window.open("", "_blank");
    void call<Code>("web.code", {}).then(
      (got) => {
        if (!tab) return;
        tab.opener = null;
        tab.location.href = got.url;
      },
      (err) => {
        tab?.close();
        fail(tf("无法打开：{err}", { err: reason(err) }));
      },
    );
  };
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
  const enter = (event: KeyboardEvent, commit: () => void) => event.key === "Enter" && !event.isComposing && commit();
  return (
    <div class="pg mpg mweb">
      <h2>
        {narrow.value && <Back to="/manage" />}
        {t("网页")}
        <span class="sp" />
        <button
          class="btn sm"
          disabled={!running || !reachable}
          title={running && !reachable ? t("仅监听 127.0.0.1，从其他电脑访问须经 SSH 转发或反向代理。") : undefined}
          onClick={openBrowser}
        >
          <Icon name="ext" />
          {t("在浏览器中打开")}
        </button>
      </h2>
      <div class="mweb-settings">
        <div class="mset">
          <div class="mset-row">
            <span class="mset-main">
              <b>{t("网页访问")}</b>
              <small>{view.enabled_text}</small>
            </span>
            <Switch on={view.enabled} label={t("网页访问")} disabled={busy} onChange={(on) => void toggle(on)} />
          </div>
          <div class="mset-row stack">
            <span class="mset-main">
              <b>{t("地址")}</b>
              <small class={view.address_bad ? "warn" : ""}>{view.address_note}</small>
            </span>
            {view.address && (
              <span class="mweb-addr">
                {view.address}
                <button class="ib sm" title={t("复制")} onClick={() => copy(view.address)}>
                  <Icon name="copy" />
                </button>
              </span>
            )}
          </div>
          <div class="mset-row">
            <span class="mset-main">
              <b>{t("端口")}</b>
              <small class={view.port_bad ? "warn" : ""}>{view.port_note}</small>
            </span>
            <input
              class="field mweb-port"
              inputMode="numeric"
              autocomplete="off"
              value={port ?? String(view.port)}
              disabled={busy}
              onInput={(event) => setPort(event.currentTarget.value)}
              onBlur={() => void commitPort()}
              onKeyDown={(event) => enter(event, () => void commitPort())}
            />
          </div>
          <div class="mset-row stack">
            <span class="mset-main">
              <b>{t("外部地址")}</b>
              <small>{t("经反向代理访问时填写。")}</small>
            </span>
            <input
              class="field mweb-origin"
              placeholder={t("例如 https://kuai.example.com")}
              autocomplete="off"
              spellcheck={false}
              value={origin ?? view.origin}
              disabled={busy}
              onInput={(event) => setOrigin(event.currentTarget.value)}
              onBlur={commitOrigin}
              onKeyDown={(event) => enter(event, commitOrigin)}
            />
          </div>
        </div>
        {view.missing && <div class="mweb-missing">{t("此版本未包含网页。")}</div>}
      </div>
      <h3 class="mweb-h">
        {t("已登录的浏览器")}
        <span class="sp" />
        <button class="btn sm" disabled={!view.enabled} onClick={newCode}>
          <Icon name="keyRound" />
          {t("生成登录码…")}
        </button>
      </h3>
      <div class="mset">
        {view.browsers.length === 0 && <div class="mweb-empty">{t("暂无已登录的浏览器")}</div>}
        {view.browsers.map((row) => (
          <div key={row.id} class="mset-row">
            <span class="mset-main">
              <b class="mweb-name" title={row.name}>
                {row.name}
              </b>
              <small>{row.line}</small>
            </span>
            <button class="ib sm" title={t("移除")} onClick={() => void revoke(row)}>
              <Icon name="trash" />
            </button>
          </div>
        ))}
      </div>
      {code && <CodeDialog code={code} share={Boolean(view.origin)} onClose={() => setCode(null)} />}
    </div>
  );
}
