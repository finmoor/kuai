// 来源（`source.*`）的名单，和添加技能、添加 MCP 两页里按来源分的几段：上面一排来源，下面一段一个。一个来源问一次、一起问，
// 回来一个画一次。分段、计数、写什么字都由核心定（`fr_front::sources`），这里只画、只调接口。
import { signal } from "@preact/signals";
import type { ComponentChildren } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import { source_asks, source_more, source_page } from "./core/fr_web";
import { SlideStrip } from "./deck";
import { t } from "./i18n";
import type { Mark } from "./icons";
import { Btn, List, Nothing, Section } from "./prefs";
import { call, can, generation, link } from "./state";
import { reason } from "./ui";
import "./shelf.css";

/** 主机回的名单（原样的 JSON）；没读到过是空的 */
export const sources = signal("");
/** 没读到的原因 */
export const sourcesError = signal("");
/** 正在读 */
export const sourcesBusy = signal(false);

export function takeSources(list: unknown): void {
  sources.value = JSON.stringify(list);
  sourcesError.value = "";
}

/** 读名单；`refresh` 是各个来源都重新取一遍。 */
export async function loadSources(refresh = false): Promise<void> {
  if (link.value.phase !== "live") return;
  // 旧版主机没有名单：只有「常用」
  if (!can("sources")) return takeSources([]);
  sourcesBusy.value = true;
  await call("source.list", { refresh }).then(takeSources, (err) => void (sourcesError.value = reason(err)));
  sourcesBusy.value = false;
}

// 下面几样同核心 `fr_front::sources` 里的（去掉名字前面的 Src）
export interface ShelfRow {
  url: string;
  index: number;
  name: string;
  mark: Mark;
  about: string;
  at: string;
  site: string;
  able: boolean;
  act: string;
}
export interface ShelfSection {
  id: string;
  title: string;
  note: string;
  warn: boolean;
  busy: boolean;
  rows: ShelfRow[];
  more: string;
  next: string;
}
interface Page {
  tabs: { id: string; name: string; count: string; on: boolean }[];
  sections: ShelfSection[];
  empty: string;
  elsewhere: string;
}
interface Ask {
  url: string;
  query: string;
}
/** 一个来源回的（核心 `Got`） */
interface Got {
  url: string;
  items: { error?: string; next?: string };
}

const read = <T,>(text: string) => JSON.parse(text) as T;

/** 停手多久（毫秒）才去问 */
const PAUSE = 300;

/** 停手以后的字；清空了的马上就是。 */
function usePaused(text: string): string {
  const [now, setNow] = useState(text);
  useEffect(() => {
    if (text === now) return;
    if (!text) return setNow("");
    const timer = window.setTimeout(() => setNow(text), PAUSE);
    return () => window.clearTimeout(timer);
  }, [text, now]);
  return text ? now : "";
}

/** 一页的内容：`got` 交给核心找点了的是哪一个（`source_skill`、`source_service`），`query` 是它们照着问的词。 */
export interface ShelfNow {
  query: string;
  got: string;
}

/**
 * 按来源分的几段。`text` 是搜的词，`have` 是 `skills.list`、`mcp.list` 回的那一份；一段里怎么画由 `children` 定。`rest`：
 * 没在搜、看着「全部」时接在后面的，有它的不写「暂无内容」。
 */
export function Shelf(props: {
  mcp: boolean;
  text: string;
  have: string;
  rest?: ComponentChildren;
  children: (section: ShelfSection, now: ShelfNow) => ComponentChildren;
}) {
  const { mcp } = props;
  const query = usePaused(props.text);
  const [picked, setPicked] = useState("");
  // 问到的，照「词、来源」记着：换了词的旧回答用不上，换回来不用再问
  const [all, setAll] = useState<Record<string, Got>>({});
  // 问过了的：回来了还没画出来时也不再问
  const asked = useRef(new Set<string>());
  const live = link.value.phase === "live";
  const keyOf = (url: string) => `${query}\n${url}`;
  const list = sources.value;
  const asks = list ? read<Ask[]>(source_asks(mcp, list, query, picked)) : [];

  const send = async (ask: Ask, refresh: boolean) => {
    const key = keyOf(ask.url);
    if (asked.current.has(key) && !refresh) return;
    asked.current.add(key);
    const items = await call<Got["items"]>("source.items", { ...ask, refresh }).catch((err) => ({ error: reason(err) }));
    setAll((old) => ({ ...old, [key]: { url: ask.url, items } }));
  };
  useEffect(() => void loadSources(), [live, generation.value]);
  // 断开时没问成的，连上再问
  useEffect(() => {
    for (const key of Object.keys(all)) if (all[key].items.error) asked.current.delete(key);
    setAll((old) => Object.fromEntries(Object.entries(old).filter(([, one]) => !one.items.error)));
  }, [generation.value]);
  useEffect(() => {
    if (live) for (const ask of asks) if (!all[keyOf(ask.url)]) void send(ask, false);
  });

  if (!list) {
    return (
      <List>
        <Nothing>{sourcesError.value || (live ? t("正在读取…") : t("主机未连接"))}</Nothing>
      </List>
    );
  }
  const got = JSON.stringify(asks.map((ask) => all[keyOf(ask.url)]).filter(Boolean));
  const page = read<Page>(source_page(mcp, list, got, query, picked, props.have));
  const now = page.tabs.find((tab) => tab.on)?.id ?? "";
  const again = (url: string) => {
    const ask = asks.find((one) => one.url === url);
    if (!ask) return;
    setAll(({ [keyOf(url)]: _, ...old }) => old);
    void send(ask, true);
  };
  const rest = !query && now === "" ? props.rest : undefined;
  return (
    <div class="shelf">
      {page.tabs.length > 0 && (
        <SlideStrip
          chips
          label={t("来源")}
          now={now}
          items={page.tabs.map((tab) => ({ key: tab.id, text: tab.name, count: tab.count ? Number(tab.count) : undefined }))}
          onPick={setPicked}
        />
      )}
      {page.sections.map((section) => (
        <Section
          key={section.id}
          title={section.title}
          note={section.note}
          warn={section.warn}
          side={
            section.warn ? (
              <Btn disabled={!live} onClick={() => again(section.id)}>
                {t("重试")}
              </Btn>
            ) : (
              section.more && <Btn onClick={() => setPicked(section.id)}>{section.more}</Btn>
            )
          }
        >
          {section.busy ? (
            <List>
              <Waiting text={query ? t("正在搜索…") : t("正在读取…")} />
            </List>
          ) : (
            section.rows.length > 0 && props.children(section, { query, got })
          )}
          {section.next && (
            <More
              key={section.next}
              load={async () => {
                const items = await call<Got["items"]>("source.items", { ...asks.find((ask) => ask.url === section.id), next: section.next });
                const key = keyOf(section.id);
                setAll((old) => (old[key] ? { ...old, [key]: read<Got>(source_more(JSON.stringify(old[key]), JSON.stringify({ url: section.id, items }))) } : old));
              }}
            />
          )}
        </Section>
      ))}
      {page.empty && !rest && (
        <List>
          <Nothing>
            {page.empty}
            {page.elsewhere && <Btn onClick={() => setPicked("")}>{page.elsewhere}</Btn>}
          </Nothing>
        </List>
      )}
      {rest}
    </div>
  );
}

/** 正在读、正在搜索。 */
export function Waiting(props: { text: string }) {
  return (
    <p class="mcp-said">
      <i class="spin sm" />
      {props.text}
    </p>
  );
}

/** 列到底了：露出来就取下一页；没取成的写原因、给「重试」。 */
function More(props: { load: () => Promise<void> }) {
  const box = useRef<HTMLDivElement>(null);
  const [bad, setBad] = useState("");
  const run = () => {
    setBad("");
    props.load().catch((err) => setBad(reason(err)));
  };
  useEffect(() => {
    const watch = new IntersectionObserver((seen) => {
      if (!seen.some((one) => one.isIntersecting)) return;
      watch.disconnect();
      run();
    });
    watch.observe(box.current!);
    return () => watch.disconnect();
  }, []);
  return (
    <div ref={box}>
      {bad ? (
        <p class="mcp-said">
          <span>{bad}</span>
          <Btn onClick={run}>{t("重试")}</Btn>
        </p>
      ) : (
        <Waiting text={t("正在读取…")} />
      )}
    </div>
  );
}
