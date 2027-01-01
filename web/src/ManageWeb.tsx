// 管理此主机 → 网页（同电脑版 fr-app/src/web_page.rs）：网页访问的设置、已登录的浏览器、登录码。网页本身可能就
// 跑在这上面：关掉会断开这一页，先问；改了端口且是从旧端口直接打开的就跳到新端口（Cookie 不分端口）。
import { useEffect, useRef, useState } from "preact/hooks";
import { qr, web_port_typed, web_view } from "./core/fr_web";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { Strip } from "./lay";
import { Aside, Btn, Card, Lead, Line, List, ListRow, Nothing, PrefPage, Section, Words } from "./prefs";
import { call, generation, handshake, link, via } from "./state";
import { confirm, copyText, Dialog, fail, input, reason, Switch } from "./ui";
import { logout, rename, type Me } from "./api";
import { leaving } from "./leave";
import { offsetAt } from "./zone";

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

const copy = (text: string) => void copyText(text);

/** 各浏览器到期那一刻我的时区（比 UTC 快几分钟）：夏令时前后不同，同电脑版按那一刻算日期。 */
function offsets(status: Status): [number, number][] {
  return (status.browsers ?? []).map((one) => [one.expires, offsetAt(one.expires * 1000)]);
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

export function WebSection(props: { me: Me }) {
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
    <PrefPage title={t("网页")} back="/manage">
      <Lead>{text}</Lead>
    </PrefPage>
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
  // 正看着登录的这台时，名单里有这个浏览器自己
  const mine = (row: BrowserRow) => !via && row.id === props.me.browser.id;
  const renameThis = async (row: BrowserRow) => {
    const name = await input({ title: t("重命名"), value: row.name, action: t("保存"), required: true, width: 420 });
    if (name === null || name.trim() === row.name) return;
    await rename(name.trim());
    load();
  };
  const signOut = async () => {
    if (await leaving(t("退出登录？"), t("退出登录"))) void logout().then(() => location.reload());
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
  const side = (
    <Aside
      disabled={!running || !reachable}
      title={running && !reachable ? t("仅监听 127.0.0.1，从其他电脑访问须经 SSH 转发或反向代理。") : undefined}
      onClick={openBrowser}
    >
      {t("在浏览器中打开")}
    </Aside>
  );
  return (
    <PrefPage title={t("网页")} side={side} back="/manage">
      {view.missing && (
        <div class="pls-warn">
          <Strip icon="triangleAlert" tone="warn">
            <span>{t("此版本未包含网页。")}</span>
          </Strip>
        </div>
      )}
      <Section>
        <Card>
          <Line title={t("网页访问")} note={view.enabled_text}>
            <Switch small on={view.enabled} label={t("网页访问")} disabled={busy} onChange={(on) => void toggle(on)} />
          </Line>
          <Line title={t("地址")} note={view.address_note} tone={view.address_bad ? "warn" : undefined}>
            {view.address && (
              <span class="mweb-addr">
                {view.address}
                <button class="ib" title={t("复制")} onClick={() => copy(view.address)}>
                  <Icon name="copy" />
                </button>
              </span>
            )}
          </Line>
          <Line title={t("端口")} note={view.port_note} tone={view.port_bad ? "warn" : undefined}>
            <input
              class="field mweb-port"
              aria-label={t("端口")}
              inputMode="numeric"
              autocomplete="off"
              value={port ?? String(view.port)}
              disabled={busy}
              onInput={(event) => setPort(event.currentTarget.value)}
              onBlur={() => void commitPort()}
              onKeyDown={(event) => enter(event, () => void commitPort())}
            />
          </Line>
          <Line title={t("外部地址")} note={t("经反向代理访问时填写。")}>
            <input
              class="field mweb-origin"
              aria-label={t("外部地址")}
              placeholder={t("例如 https://kuai.example.com")}
              autocomplete="off"
              spellcheck={false}
              value={origin ?? view.origin}
              disabled={busy}
              onInput={(event) => setOrigin(event.currentTarget.value)}
              onBlur={commitOrigin}
              onKeyDown={(event) => enter(event, commitOrigin)}
            />
          </Line>
        </Card>
      </Section>
      <Section
        title={t("已登录的浏览器")}
        side={
          <Btn disabled={!view.enabled} onClick={newCode}>
            {t("生成登录码…")}
          </Btn>
        }
      >
        <List>
          {view.browsers.length === 0 && <Nothing>{t("暂无已登录的浏览器")}</Nothing>}
          {view.browsers.map((row) => (
            <ListRow key={row.id} class="mweb-row">
              <Icon name="globe" />
              <Words title={row.name} small={mine(row) ? `${t("此浏览器")} · ${row.line}` : row.line} />
              {mine(row) ? (
                <>
                  <Btn onClick={() => void renameThis(row)}>{t("重命名…")}</Btn>
                  <Btn onClick={() => void signOut()}>{t("退出登录")}</Btn>
                </>
              ) : (
                <Btn onClick={() => void revoke(row)}>{t("移除")}</Btn>
              )}
            </ListRow>
          ))}
        </List>
      </Section>
      {code && <CodeDialog code={code} share={Boolean(view.origin)} onClose={() => setCode(null)} />}
    </PrefPage>
  );
}
