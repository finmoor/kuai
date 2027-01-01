// 管理此主机 → 来源（同电脑版 fr-app/src/source_page.rs）：插件、技能、MCP 服务共用的一份名单，加一个地址，里面有什么由主机认。
// 一行一行、移除时问什么由核心定（`fr_front::sources`），这里只画、只调接口。
import { signal } from "@preact/signals";
import { useEffect, useState } from "preact/hooks";
import { source_home, source_removal } from "./core/fr_web";
import { DirBrowser } from "./DirBrowser";
import { lang, t } from "./i18n";
import { Icon } from "./icons";
import { CreateButton, MoreButton } from "./lay";
import { loadSkills, skillShelf } from "./ManageSkills";
import { sourcesChanged } from "./pluginListing";
import { List, ListRow, Nothing, PrefPage, RefreshButton } from "./prefs";
import { loadSources, sources, sourcesBusy, sourcesError } from "./shelf";
import { call, can, core, generation, go, link, tick } from "./state";
import { autofocus, Cancel, Check, Dialog, fail, type MenuEntry, reason, Switch, useChanged } from "./ui";
import { offsetAt } from "./zone";
import "./manageSources.css";

// 下面两样同核心 `fr_front::sources` 里的（去掉名字前面的 Src）
interface Item {
  url: string;
  name: string;
  icon: "branch" | "folder" | "globe" | "puzzle";
  line: string;
  note: string;
  error: string;
  switch: boolean;
  on: boolean;
  joins: boolean;
  auto: boolean;
  remove: boolean;
}
interface Removal {
  title: string;
  body: string;
  also: string;
}

type Open = { kind: "add" } | { kind: "remove"; url: string } | null;
const dialog = signal<Open>(null);

const read = <T,>(text: string) => JSON.parse(text) as T;

/** 名单变了：插件库照它列，装着的技能可能跟着多了、少了。 */
function changed(): void {
  void loadSources();
  void loadSkills();
  if (can("plugins")) void sourcesChanged().catch(() => undefined);
}

/** 改一个来源的设置（`source.set`）。 */
export async function setSource(url: string, part: { off?: boolean; auto?: boolean }): Promise<void> {
  try {
    await call("source.set", { url, ...part });
  } catch (err) {
    fail(reason(err));
  }
  changed();
}

function Row(props: { item: Item; off: boolean }) {
  const { item, off } = props;
  const items = (): MenuEntry[] => [
    ...(item.joins ? [{ text: t("自动加入新增的技能"), on: item.auto, run: () => void setSource(item.url, { auto: !item.auto }) }] : []),
    ...(item.joins && item.remove ? [{ sep: true as const }] : []),
    ...(item.remove ? [{ text: t("移除…"), danger: true, run: () => (dialog.value = { kind: "remove", url: item.url }) }] : []),
  ];
  return (
    <ListRow class={item.switch && !item.on ? "src-off" : ""}>
      <Icon name={item.icon === "puzzle" ? "plug" : item.icon} />
      <span class="ly-words">
        <b title={item.url}>{item.name}</b>
        <small>{[item.line, item.note].filter(Boolean).join(" · ")}</small>
        {item.error && <small class="bad src-bad">{item.error}</small>}
      </span>
      {item.switch && <Switch small label={item.name} on={item.on} disabled={off} onChange={(on) => void setSource(item.url, { off: !on })} />}
      {(item.joins || item.remove) && <MoreButton disabled={off} items={items} />}
    </ListRow>
  );
}

/** 添加一个：地址，或者主机上的文件夹；要登录的目录、网站填一个请求头。 */
function AddDialog(props: { onClose: () => void }) {
  const [url, setUrl] = useState("");
  const [header, setHeader] = useState("");
  const [value, setValue] = useState("");
  const [folded, setFolded] = useState(true);
  const [browsing, setBrowsing] = useState(false);
  const [busy, setBusy] = useState(false);
  const [bad, setBad] = useState("");
  const typed = useChanged([url, header, value]);
  const live = link.value.phase === "live";
  const able = live && !busy && url.trim() !== "";
  const add = async () => {
    if (!able) return;
    setBusy(true);
    setBad("");
    try {
      await call("source.add", { url: url.trim(), header: header.trim(), value: header.trim() ? value : "" });
    } catch (err) {
      setBad(reason(err));
      setBusy(false);
      return;
    }
    changed();
    props.onClose();
  };
  const enter = (event: KeyboardEvent) => event.key === "Enter" && !event.isComposing && void add();
  if (browsing) {
    return (
      <DirBrowser
        title={t("选择文件夹")}
        start={/^([a-z]:|[/~\\])/i.test(url.trim()) ? url.trim() : undefined}
        onClose={() => setBrowsing(false)}
        onPick={(dir) => {
          setUrl(dir);
          setBad("");
          setBrowsing(false);
        }}
      />
    );
  }
  return (
    <Dialog title={t("添加来源")} onClose={props.onClose} width={520} closable={!busy} changed={typed} class="mdlg">
      <div class="src-add">
        <span class="src-url">
          <input
            class="field"
            spellcheck={false}
            ref={autofocus}
            aria-label={t("来源")}
            placeholder={t("例如 所有者/仓库、https://…")}
            value={url}
            readOnly={busy}
            onInput={(event) => {
              setUrl(event.currentTarget.value);
              setBad("");
            }}
            onKeyDown={enter}
          />
          <button type="button" class="btn" disabled={!live || busy} onClick={() => setBrowsing(true)}>
            {t("选择文件夹…")}
          </button>
        </span>
        {bad && <p class="dbad">{bad}</p>}
        <button type="button" class="src-fold" aria-expanded={!folded} onClick={() => setFolded(!folded)}>
          <Icon name={folded ? "right" : "down"} />
          {t("请求头")}
        </button>
        {!folded && (
          <span class="src-kv">
            <input class="field mono" spellcheck={false} aria-label={t("名称")} placeholder={t("例如 Authorization")} value={header} readOnly={busy} onInput={(event) => setHeader(event.currentTarget.value)} onKeyDown={enter} />
            <input class="field mono" type="password" autocomplete="off" aria-label={t("值")} placeholder={t("值")} value={value} readOnly={busy} onInput={(event) => setValue(event.currentTarget.value)} onKeyDown={enter} />
          </span>
        )}
      </div>
      <div class="dbtns">
        <Cancel disabled={busy} />
        <button class="btn pri" disabled={!able} onClick={() => void add()}>
          {busy && <i class="spin sm" />}
          {t("添加")}
        </button>
      </div>
    </Dialog>
  );
}

function RemoveDialog(props: { url: string; onClose: () => void }) {
  const [view] = useState(() => read<Removal | null>(source_removal(sources.value, props.url, skillShelf() || '{"skills":[],"programs":[]}')));
  const [skills, setSkills] = useState(false);
  const [busy, setBusy] = useState(false);
  const [bad, setBad] = useState("");
  useEffect(() => {
    if (!view) props.onClose();
  }, []);
  if (!view) return null;
  const remove = async () => {
    setBusy(true);
    setBad("");
    try {
      await call("source.remove", { url: props.url, skills });
    } catch (err) {
      setBad(reason(err));
      setBusy(false);
      return;
    }
    changed();
    props.onClose();
  };
  return (
    <Dialog title={view.title} onClose={props.onClose} width={420} closable={!busy}>
      <p class="dbody">{view.body}</p>
      {view.also && <Check label={view.also} on={skills} onChange={setSkills} />}
      {bad && <p class="dbad">{bad}</p>}
      <div class="dbtns">
        <Cancel disabled={busy} />
        <button class="btn dgr" disabled={busy} onClick={() => void remove()}>
          {busy && <i class="spin sm" />}
          {t("移除")}
        </button>
      </div>
    </Dialog>
  );
}

export function SourcesSection() {
  void lang.value;
  void tick.value;
  const live = link.value.phase === "live";
  // 回到这一页、重连上、同步过来新的：再读一遍
  const turn = core()?.sync_turn() ?? 0;
  useEffect(() => {
    void loadSources();
    void loadSkills();
  }, [live, generation.value, turn]);
  // 旧版主机没有这一页（换过来的、收藏的网址）
  const none = live && !can("sources");
  useEffect(() => {
    if (none) go("/settings", true);
  }, [none]);
  useEffect(() => () => void (dialog.value = null), []);
  const now = Date.now();
  const list = sources.value ? read<Item[]>(source_home(sources.value, now, offsetAt(now))) : null;
  const open = dialog.value;
  const close = () => (dialog.value = null);
  const side = (
    <>
      <RefreshButton busy={sourcesBusy.value} disabled={!live || sourcesBusy.value} onClick={() => void loadSources(true)} />
      <CreateButton text={t("添加…")} disabled={!live} onClick={() => (dialog.value = { kind: "add" })} />
    </>
  );
  return (
    <PrefPage title={t("来源|列表")} note={t("插件、技能和 MCP 服务共用")} side={side} back="/settings" wide>
      <List>
        {!list && <Nothing>{sourcesError.value || (live ? t("正在读取…") : t("主机未连接"))}</Nothing>}
        {list && sourcesError.value && <Nothing>{sourcesError.value}</Nothing>}
        {list?.map((item) => <Row key={item.url} item={item} off={!live} />)}
      </List>
      {open?.kind === "add" && <AddDialog onClose={close} />}
      {open?.kind === "remove" && <RemoveDialog key={open.url} url={open.url} onClose={close} />}
    </PrefPage>
  );
}
